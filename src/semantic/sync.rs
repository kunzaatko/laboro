//! `index sync`: converge each configured index's Qdrant collection to the Zotero library.
//!
//! Per target and index, [`classify`] compares the attachment's fingerprint for that index with
//! what the index's collection stores; only changed targets are extracted, chunked (once per
//! distinct chunking), enriched, embedded (once per vector, through the [`EmbeddingCache`]) and
//! upserted, then their stale points are deleted. Every write is idempotent (deterministic point
//! IDs), so a rerun after any interruption converges. [`plan_deletions`] decides which indexed
//! attachments and items an unscoped sync removes. A rebuild is a sync that first plans each
//! collection with [`plan_rebuild`]: it replaces the selection's points in place, or recreates a
//! collection whose layout differs, guarded by what that removes.
//!
//! Targets run through the concurrent [`pipeline`]: extraction runs ahead while earlier targets
//! are chunked, enriched, embedded and written. An attachment's points in one index are upserted
//! only once all of them are embedded, a failure fails only that attachment in that index, and
//! deletions of absent attachments run after every target has finished. Document points (one per
//! item, from its metadata) are written after the targets, in batches.
//!
//! Every point records in `index.usage` what its vectors and enrichment cost to make (from the
//! request or the cache entry), and the run's [`Summary`] carries what it requested from providers,
//! by index, vector and endpoint ([`Ledger`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::semantic::cache::image_pixels;
use crate::semantic::embedding::{Batch, EmbeddingClient};
use crate::semantic::embedding_cache::{self, EmbeddingCache, Entry};
use crate::semantic::enrich::{EnrichError, EnrichStats, Enricher, EnrichmentConfig, Target};
use crate::semantic::extract::{
    ExtractPlan, ExtractService, ITEM_NOT_FOUND, Prepared, SelectorUnion, TargetRow, TargetStatus, Withdrawn, no_chunks,
};
use crate::semantic::index::{self, DocumentFingerprintInputs, FingerprintInputs, IndexStamp};
use crate::semantic::links::{AttachmentLinks, item_links};
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::{CHUNKER_VERSION, Chunk, ChunkingConfig, Element, Paper, chunk_paper};
use crate::semantic::mineru::document;
use crate::semantic::pages::PageCount;
use crate::semantic::payload::{attachment_payload, parent_item_payload};
use crate::semantic::pipeline;
use crate::semantic::profiles::{IndexConfig, Level, Profiles, VectorConfig, VectorKind};
use crate::semantic::progress::{Change, Lane, Level as LogLevel, Progress, Row, Stage, Step, TargetId, TargetWeight};
use crate::semantic::qdrant::{IndexedAttachment, IndexedState, Point, QdrantStore, VectorSchema, VectorValue};
use crate::semantic::tags::{ItemStates, State, StateNames, TagsConfig, retag};
use crate::semantic::usage::{self, EnrichmentUsage, Key, Kind, Ledger, Tally, VectorUsage};
use crate::text::safe_text;
use crate::zotero::driver::ZoteroDriver;
use crate::zotero::indexing_source::LibraryIdentity;

/// A deletion set larger than this and larger than half of the indexed attachments needs `--force`.
const DELETION_GUARD_MIN: usize = 10;

/// Zotero item types that never get a document point.
const NON_DOCUMENT_TYPES: [&str; 3] = ["attachment", "note", "annotation"];

/// What sync does for one target in one index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Nothing is indexed for the attachment yet.
    Index,
    /// The attachment's fingerprint changed: re-embed and replace its points.
    Reindex,
    /// Same content: remove leftover stale points and refresh the parent metadata.
    UpdateMetadata,
    Unchanged,
    /// Outdated, but re-indexing needs model requests: kept until `--update`. Only a run's outcome.
    Deferred,
}

impl Action {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Reindex => "reindex",
            Self::UpdateMetadata => "update-metadata",
            Self::Unchanged => "unchanged",
            Self::Deferred => "deferred",
        }
    }

    fn needs_embedding(self) -> bool {
        matches!(self, Self::Index | Self::Reindex)
    }

    /// How a plan row marks the action.
    pub(crate) const fn change(self) -> Change {
        match self {
            Self::Index => Change::Add,
            Self::Reindex | Self::UpdateMetadata => Change::Modify,
            Self::Unchanged | Self::Deferred => Change::Same,
        }
    }
}

/// A cache miss of a cache-only re-index: nothing was requested.
#[derive(Debug, thiserror::Error)]
#[error("re-indexing needs model requests")]
struct Deferred;

fn is_deferred(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<Deferred>())
}

/// A row's title: the item's title, or `(untitled)`.
fn untitled(title: Option<&str>) -> String {
    safe_text(title.unwrap_or("(untitled)"))
}

/// The fixed columns of a plan row: the action and the index.
fn plan_head(action: &str, index: &str) -> String {
    format!("{action:<15} {index:<12}")
}

/// One `delete` row per removed key of `index`: the title its points carry, the key and `why`.
fn removal_rows(
    progress: &dyn Progress,
    index: &str,
    keys: &[String],
    indexed: &BTreeMap<String, IndexedAttachment>,
    why: impl Fn(&str) -> &'static str,
) {
    for key in keys {
        progress.row(&Row {
            change: Change::Delete,
            head: plan_head("delete", index),
            title: Some(untitled(indexed.get(key).and_then(|entry| entry.title.as_deref()))),
            tail: format!("[{key}] {}", why(key)),
        });
    }
}

/// Why a withdrawn attachment's points go: its own reason, or its parent's.
fn withdrawn_reason<'a>(
    withdrawn: &'a BTreeMap<String, Withdrawn>,
    indexed: &'a BTreeMap<String, IndexedAttachment>,
) -> impl Fn(&str) -> &'static str + 'a {
    move |key| {
        let parent = || indexed.get(key)?.parent.as_ref().and_then(|parent| withdrawn.get(parent));
        withdrawn.get(key).or_else(parent).map_or("withdrawn", |reason| reason.reason())
    }
}

/// Why an unqualified document point goes: its item is trashed, excluded or no longer qualifies.
fn unqualified_reason(withdrawn: &BTreeMap<String, Withdrawn>) -> impl Fn(&str) -> &'static str + '_ {
    move |key| match withdrawn.get(key) {
        Some(Withdrawn::Trashed) => "document, in trash",
        Some(Withdrawn::Excluded) => "document, excluded",
        None => "document, no longer qualifies",
    }
}

/// Compares an attachment's current fingerprint and parent hash with the collection.
pub(crate) fn classify(fingerprint: &str, parent_hash: &str, indexed: Option<&IndexedAttachment>) -> Action {
    let Some(indexed) = indexed else {
        return Action::Index;
    };
    if !indexed.fingerprints.contains(fingerprint) {
        return Action::Reindex;
    }
    // Extra fingerprints are stale points left by an interrupted re-index.
    if indexed.fingerprints.len() > 1 || indexed.parent_hashes != BTreeSet::from([parent_hash.to_owned()]) {
        return Action::UpdateMetadata;
    }
    Action::Unchanged
}

/// The outcome of the deletion check of an unscoped sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Deletion {
    Delete(Vec<String>),
    /// Too many deletions without `--force`; carries the refused count.
    Refused(usize),
    /// Some attachment listings failed, so absence proves nothing.
    IncompleteListing,
}

/// Indexed keys absent from the library listing. An empty listing deletes nothing and a large
/// deletion set needs `force`.
pub(crate) fn plan_deletions(
    listed: &BTreeSet<String>,
    indexed: &BTreeMap<String, IndexedAttachment>,
    listing_complete: bool,
    force: bool,
) -> Deletion {
    if listed.is_empty() {
        return Deletion::Delete(Vec::new());
    }
    if !listing_complete {
        return Deletion::IncompleteListing;
    }
    let absent: Vec<String> = indexed.keys().filter(|key| !listed.contains(*key)).cloned().collect();
    if !force && exceeds_guard(absent.len(), indexed.len()) {
        return Deletion::Refused(absent.len());
    }
    Deletion::Delete(absent)
}

/// Whether removing `removed` of `indexed` attachments or items needs `--force`: more than
/// [`DELETION_GUARD_MIN`] and more than half.
fn exceeds_guard(removed: usize, indexed: usize) -> bool {
    removed > DELETION_GUARD_MIN && removed * 2 > indexed
}

/// What a listing can (re-)index: the listed attachments that are not skipped and the items that
/// get a document point.
pub(crate) struct Selection {
    attachments: BTreeSet<String>,
    items: BTreeSet<String>,
    /// Every parent's attachment listing and every item lookup succeeded.
    complete: bool,
    /// `--all`: the selection is the library.
    all: bool,
}

impl Selection {
    pub(crate) fn of(plan: &ExtractPlan, all: bool) -> Self {
        Self {
            attachments: plan
                .rows
                .iter()
                .filter(|row| {
                    !row.attachment_key.is_empty()
                        && !matches!(row.status, TargetStatus::Skipped | TargetStatus::Excluded)
                })
                .map(|row| row.attachment_key.clone())
                .collect(),
            items: plan
                .parents
                .iter()
                .filter(|parent| documentable(&parent.data))
                .map(|parent| parent.key.clone())
                .collect(),
            complete: plan.rows.iter().all(|row| !row.attachment_key.is_empty()),
            all,
        }
    }
}

/// Titles a recreation warning names at most.
const REMOVED_TITLES: usize = 5;

/// What a rebuild does with one index's collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Rebuild {
    /// The collection does not exist: create it and index the selection.
    Create,
    /// The layout matches: replace the selection's points and keep the others.
    InPlace,
    /// The layout differs: drop and recreate the collection, which loses what is outside the
    /// selection; `refused` without `--force` when that is not allowed.
    Recreate {
        differences: Vec<String>,
        removed: Removed,
        refused: bool,
    },
}

/// The indexed attachments and items outside the selection, which a recreation removes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Removed {
    pub(crate) attachments: usize,
    pub(crate) items: usize,
    /// The first distinct titles from their payloads, at most [`REMOVED_TITLES`].
    pub(crate) titles: Vec<String>,
}

impl Removed {
    fn count(&self) -> usize {
        self.attachments + self.items
    }
}

/// Plans one index's rebuild from its collection: whether it `exists`, how its layout differs
/// from the configuration and what it holds. Recreating removes everything outside the
/// selection; without `force` a scoped selection refuses any removal and `--all` refuses what the
/// guard of [`plan_deletions`] refuses, or anything when the listing is incomplete.
pub(crate) fn plan_rebuild(
    exists: bool,
    differences: Vec<String>,
    state: &IndexedState,
    selection: &Selection,
    force: bool,
) -> Rebuild {
    if !exists {
        return Rebuild::Create;
    }
    if differences.is_empty() {
        return Rebuild::InPlace;
    }
    let outside = |indexed: &'_ BTreeMap<String, IndexedAttachment>, selected: &BTreeSet<String>| {
        indexed.iter().filter(|(key, _)| !selected.contains(*key)).map(|(_, entry)| entry.clone()).collect::<Vec<_>>()
    };
    let attachments = outside(&state.attachments, &selection.attachments);
    let items = outside(&state.documents, &selection.items);
    let refuses = |removed: usize, indexed: usize, complete: bool| {
        removed > 0 && (!selection.all || !complete || exceeds_guard(removed, indexed))
    };
    let refused = !force
        && (refuses(attachments.len(), state.attachments.len(), selection.complete)
            || refuses(items.len(), state.documents.len(), true));
    let mut titles: Vec<String> = Vec::new();
    for title in attachments.iter().chain(&items).filter_map(|entry| entry.title.as_deref()) {
        if titles.len() == REMOVED_TITLES {
            break;
        }
        if !titles.iter().any(|known| known == title) {
            titles.push(title.to_owned());
        }
    }
    Rebuild::Recreate {
        differences,
        removed: Removed {
            attachments: attachments.len(),
            items: items.len(),
            titles,
        },
        refused,
    }
}

impl Rebuild {
    fn is_refused(&self) -> bool {
        matches!(
            self,
            Self::Recreate {
                refused: true,
                ..
            }
        )
    }

    /// The state the targets are classified against: the collection as the rebuild leaves it
    /// before writing. In place, the selection's fingerprints are forgotten so that every
    /// selected attachment and item is written again.
    fn state(&self, mut state: IndexedState, selection: &Selection) -> IndexedState {
        match self {
            Self::InPlace => {
                for (key, indexed) in &mut state.attachments {
                    if selection.attachments.contains(key) {
                        indexed.fingerprints.clear();
                    }
                }
                for (key, indexed) in &mut state.documents {
                    if selection.items.contains(key) {
                        indexed.fingerprints.clear();
                    }
                }
                state
            }
            Self::Create
            | Self::Recreate {
                ..
            } => IndexedState::default(),
        }
    }

    /// The plan row naming what happens to the index's collection.
    fn row(&self, index: &IndexConfig) -> Row {
        let collection = &index.collection;
        let (change, action, tail) = match self {
            Self::Create => (Change::Add, "create", format!("collection {collection}")),
            Self::InPlace => (Change::Modify, "rebuild", format!("collection {collection} in place")),
            Self::Recreate {
                differences,
                ..
            } => (
                Change::Modify,
                "recreate",
                format!("collection {collection} (layout differs: {})", differences.join("; ")),
            ),
        };
        Row {
            change,
            head: plan_head(action, &index.name),
            title: None,
            tail,
        }
    }

    /// The warning about what recreating the collection removes, when it removes anything.
    fn warning(&self, index: &str, dry_run: bool) -> Option<String> {
        let Self::Recreate {
            removed,
            refused,
            ..
        } = self
        else {
            return None;
        };
        if removed.count() == 0 {
            return None;
        }
        let titles: Vec<String> = removed.titles.iter().map(|title| format!("\"{}\"", safe_text(title))).collect();
        let what = format!(
            "{} and {} outside the selection{}",
            crate::format::counted(removed.attachments as u64, "attachment"),
            crate::format::counted(removed.items as u64, "item"),
            if titles.is_empty() {
                String::new()
            } else {
                format!(", among them {}", titles.join(", "))
            }
        );
        Some(match (refused, dry_run) {
            (true, true) => {
                format!("{index}: recreating the collection would remove {what}; refused without --force")
            }
            (true, false) => format!("{index}: refused to recreate the collection, which would remove {what}"),
            (false, true) => format!("{index}: recreating the collection would remove {what}"),
            (false, false) => format!("{index}: recreating the collection removes {what}"),
        })
    }
}

/// Fixed inputs of one sync run.
pub(crate) struct Settings<'a> {
    pub(crate) library: LibraryIdentity,
    pub(crate) mineru: &'a MineruConfig,
    /// `None` without `[enrichment.TARGET]` tables.
    pub(crate) enrichment: Option<&'a EnrichmentConfig>,
    pub(crate) profiles: &'a Profiles,
    /// The indexes the run converges: every configured one, or those named by `--index`.
    pub(crate) indexes: &'a [IndexConfig],
    pub(crate) tags: &'a TagsConfig,
}

impl Settings<'_> {
    /// The parent projection of an item's `data`, without laboro's state tags.
    fn parent_payload(&self, data: &Value) -> Value {
        parent_item_payload(&self.tags.names.without_state_tags(data))
    }

    /// The index's vectors of one level, in configuration order.
    fn vectors_at<'v>(&'v self, index: &'v IndexConfig, level: Level) -> Vec<&'v VectorConfig> {
        self.profiles.vectors_of(index).filter(|vector| vector.level() == level).collect()
    }

    /// The index's attachment-level vectors (chunk and element levels), in configuration order.
    fn attachment_vectors<'v>(&'v self, index: &'v IndexConfig) -> Vec<&'v VectorConfig> {
        self.profiles.vectors_of(index).filter(|vector| vector.level().is_attachment()).collect()
    }

    /// The definitions of the index's document-level vectors.
    fn document_definitions(&self, index: &IndexConfig) -> Vec<Value> {
        self.vectors_at(index, Level::Document).into_iter().map(|vector| self.profiles.definition(vector)).collect()
    }

    /// Whether processing a target needs its result's images: figures described by a vision
    /// model or embedded by an image vector.
    pub(crate) fn needs_images(&self) -> bool {
        self.enrichment.is_some_and(EnrichmentConfig::needs_images)
            || self.indexes.iter().any(|index| self.profiles.vectors_of(index).any(VectorConfig::is_image))
    }

    /// The index's embedding space ([`index::space`]): its attachment-level dense vectors.
    fn space(&self, index: &IndexConfig) -> String {
        let vectors: Vec<Value> = self
            .attachment_vectors(index)
            .into_iter()
            .filter_map(|vector| {
                let embedding = self.profiles.definition(vector).get("embedding").cloned()?;
                Some(json!({"name": vector.name, "embedding": embedding}))
            })
            .collect();
        index::space(&vectors)
    }

    /// The definitions of the index's attachment-level vectors: the attachment fingerprint's input.
    fn attachment_definitions(&self, index: &IndexConfig) -> Vec<Value> {
        self.attachment_vectors(index).into_iter().map(|vector| self.profiles.definition(vector)).collect()
    }
}

/// The named vectors an index's collection holds, dense sizes from the endpoints' configured
/// `dimensions`.
pub(crate) fn vector_schema(profiles: &Profiles, index: &IndexConfig) -> VectorSchema {
    let mut schema = VectorSchema::default();
    for vector in profiles.vectors_of(index) {
        match &vector.kind {
            VectorKind::Dense {
                embedding,
            } => {
                if let Some(endpoint) = profiles.embeddings.get(embedding) {
                    schema.dense.insert(vector.name.clone(), u64::from(endpoint.dimensions));
                }
            }
            VectorKind::Bm25(_) => {
                schema.bm25.insert(vector.name.clone());
            }
        }
    }
    schema
}

pub(crate) enum Mode<'a> {
    /// Reads Zotero, the caches and the collections only; never contacts an endpoint. Plans with
    /// the run's `force` and `rebuild`.
    DryRun {
        force: bool,
        rebuild: bool,
        update: bool,
    },
    Write {
        /// Clients of the embedding endpoints the selected indexes use, by endpoint name.
        embedders: &'a BTreeMap<String, EmbeddingClient>,
        cache: &'a EmbeddingCache,
        /// Present when an `[enrichment.TARGET]` is configured.
        enricher: Option<&'a Enricher>,
        force: bool,
        /// Rebuild the selection: plan each collection with [`plan_rebuild`] first.
        rebuild: bool,
        /// Re-index outdated attachments even when that needs model requests.
        update: bool,
    },
}

/// What one index did with one target.
#[derive(Debug)]
pub(crate) struct IndexOutcome {
    pub(crate) index: String,
    pub(crate) action: Action,
    /// Point count (re-indexed targets) or the error text.
    pub(crate) result: Result<usize, String>,
}

/// One processed target, reported as it finishes.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub(crate) title: String,
    pub(crate) attachment_key: String,
    /// The indexes whose action was not `unchanged`.
    pub(crate) indexes: Vec<IndexOutcome>,
    /// Enrichment requests and cache hits, when enrichment ran.
    pub(crate) enrichment: Option<EnrichStats>,
    pub(crate) elapsed: Duration,
}

impl Outcome {
    /// The result row: no secrets and no local paths. Its change is `+` when every index was new,
    /// `=` when none changed, `!` when one failed and `~` otherwise.
    pub(crate) fn row(&self) -> Row {
        // One index: its action and name are the row's head; several: each names its own.
        let single = self.indexes.len() == 1;
        let details: Vec<String> = self
            .indexes
            .iter()
            .map(|outcome| {
                let detail = match (&outcome.result, outcome.action) {
                    (Err(error), _) => format!("FAILED: {}", safe_text(error)),
                    (Ok(_), Action::Deferred) => String::new(),
                    (Ok(points), action) if action.needs_embedding() => crate::format::counted(*points as u64, "point"),
                    (Ok(_), _) => "ok".to_owned(),
                };
                if single {
                    detail
                } else {
                    format!("{}: {} {detail}", outcome.index, outcome.action.label()).trim_end().to_owned()
                }
            })
            .filter(|detail| !detail.is_empty())
            .collect();
        let labels: BTreeSet<&str> = self.indexes.iter().map(|outcome| outcome.action.label()).collect();
        let names: Vec<&str> = self.indexes.iter().map(|outcome| outcome.index.as_str()).collect();
        let action = match labels.len() {
            1 => labels.first().copied().unwrap_or_default(),
            _ => "update",
        };
        let enrichment = self
            .enrichment
            .map(|stats| {
                let requests = crate::format::counted(stats.requests as u64, "request");
                match stats.cache_hits {
                    0 => format!(" (enrichment: {requests})"),
                    hits => format!(" (enrichment: {requests}, {} cached)", crate::format::count(hits as u64)),
                }
            })
            .unwrap_or_default();
        let mut changes = self.indexes.iter().map(|outcome| outcome.action.change());
        let first = changes.next();
        let change = match first {
            _ if self.indexes.iter().any(|outcome| outcome.result.is_err()) => Change::Fail,
            None => Change::Same,
            Some(first) if changes.all(|change| change == first) => first,
            Some(_) => Change::Modify,
        };
        let details = if details.is_empty() {
            String::new()
        } else {
            format!(" {}", details.join("; "))
        };
        Row {
            change,
            head: plan_head(action, &names.join(",")),
            title: Some(safe_text(&self.title)),
            tail: format!("[{}]{details}{enrichment} ({})", self.attachment_key, crate::format::duration(self.elapsed)),
        }
    }
}

/// Counts for the final summary line and the exit status, and what the run spent. Attachment
/// counts are per attachment and index. `--json` prints the counts with the names of the line.
#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub(crate) struct Summary {
    pub(crate) indexed: usize,
    pub(crate) reindexed: usize,
    #[serde(rename = "updated_metadata")]
    pub(crate) metadata_updated: usize,
    pub(crate) unchanged: usize,
    /// Outdated attachments left for `--update`.
    pub(crate) deferred: usize,
    pub(crate) skipped: usize,
    /// Document points written (or, in a dry run, to write).
    pub(crate) documents: usize,
    /// Attachments and items whose points were deleted.
    pub(crate) deleted: usize,
    pub(crate) failed: usize,
    pub(crate) refused_deletions: usize,
    /// What the run requested from embedding and enrichment endpoints; cache hits spend nothing.
    #[serde(skip)]
    pub(crate) spent: Ledger,
}

impl Summary {
    pub(crate) fn is_failure(&self) -> bool {
        self.failed > 0 || self.refused_deletions > 0
    }

    pub(crate) fn line(&self, dry_run: bool) -> String {
        let prefix = if dry_run {
            "Totals (dry run)"
        } else {
            "index: summary"
        };
        format!(
            "{prefix}: indexed={} reindexed={} updated-metadata={} unchanged={} deferred={} skipped={} \
             documents={} deleted={} failed={} refused-deletions={}",
            self.indexed,
            self.reindexed,
            self.metadata_updated,
            self.unchanged,
            self.deferred,
            self.skipped,
            self.documents,
            self.deleted,
            self.failed,
            self.refused_deletions
        )
    }

    /// Label and count rows for the summary table, in the order of [`Summary::line`].
    pub(crate) fn rows(&self) -> [(&'static str, usize); 10] {
        [
            ("indexed", self.indexed),
            ("reindexed", self.reindexed),
            ("updated metadata", self.metadata_updated),
            ("unchanged", self.unchanged),
            ("deferred", self.deferred),
            ("skipped", self.skipped),
            ("document points", self.documents),
            ("deleted", self.deleted),
            ("failed", self.failed),
            ("refused deletions", self.refused_deletions),
        ]
    }

    /// Counts one finished target in one index: its action when it succeeded, a failure otherwise.
    fn record(&mut self, action: Action, succeeded: bool) {
        if succeeded {
            self.count(action);
        } else {
            self.failed += 1;
        }
    }

    fn count(&mut self, action: Action) {
        match action {
            Action::Index => self.indexed += 1,
            Action::Reindex => self.reindexed += 1,
            Action::UpdateMetadata => self.metadata_updated += 1,
            Action::Unchanged => self.unchanged += 1,
            Action::Deferred => self.deferred += 1,
        }
    }

    /// Counts what a recreation removes: deleted, or refused.
    fn recreation(&mut self, rebuild: &Rebuild) {
        if let Rebuild::Recreate {
            removed,
            refused,
            ..
        } = rebuild
        {
            if *refused {
                self.refused_deletions += removed.count();
            } else {
                self.deleted += removed.count();
            }
        }
    }

    fn deletion(&mut self, deletion: &Deletion, what: &str, index: &str, dry_run: bool, progress: &dyn Progress) {
        match deletion {
            Deletion::Delete(keys) => self.deleted += keys.len(),
            Deletion::Refused(count) => {
                progress.log(
                    LogLevel::Warning,
                    &if dry_run {
                        format!("{index}: deletion of {count} {what} would be refused without --force")
                    } else {
                        format!("{index}: refused to delete {count} {what}; rerun with --force if intended")
                    },
                );
                self.refused_deletions += count;
            }
            Deletion::IncompleteListing => {
                progress.log(
                    LogLevel::Warning,
                    &format!("{index}: deletion skipped: the attachment listing is incomplete"),
                );
            }
        }
    }
}

/// One target's fingerprint and action in one index.
struct IndexAction {
    /// Position in [`Settings::indexes`].
    index: usize,
    fingerprint: String,
    action: Action,
    /// Re-index only from the caches: outdated, without `--update`.
    cache_only: bool,
    /// The stored parent hash differs.
    parent_changed: bool,
    /// The index's embedding space differs from its points'.
    space_changed: bool,
}

impl IndexAction {
    /// Why the attachment is re-indexed or updated, as far as the stored points tell.
    const fn reason(&self) -> &'static str {
        match self.action {
            Action::Reindex if self.space_changed => "embedding changed",
            Action::Reindex => "content or settings changed",
            Action::UpdateMetadata if self.parent_changed => "metadata changed",
            Action::UpdateMetadata => "stale points",
            Action::Index | Action::Unchanged | Action::Deferred => "",
        }
    }
}

struct Planned<'a> {
    row: &'a TargetRow,
    /// Only indexes with attachment-level vectors.
    indexes: Vec<IndexAction>,
}

impl Planned<'_> {
    fn needs_embedding(&self) -> bool {
        self.indexes.iter().any(|index| index.action.needs_embedding())
    }

    /// Every index the target is (re-)embedded in may only use the caches.
    fn is_cache_only(&self) -> bool {
        self.indexes.iter().filter(|index| index.action.needs_embedding()).all(|index| index.cache_only)
    }

    /// The target is (re-)embedded somewhere, may send requests, and has no cached MinerU result.
    fn needs_extraction(&self) -> bool {
        self.needs_embedding() && !self.row.is_cached() && !self.is_cache_only()
    }

    fn is_unchanged(&self) -> bool {
        self.indexes.iter().all(|index| index.action == Action::Unchanged)
    }
}

/// One item's document point in one index.
struct DocumentTarget {
    key: String,
    parent_item: Value,
    links: Value,
    fingerprint: String,
}

/// What sync does with the document points of one index.
struct DocumentPlan {
    /// Position in [`Settings::indexes`].
    index: usize,
    write: Vec<DocumentTarget>,
    /// Items whose current point exists next to stale ones: `(key, fingerprint)`.
    stale: Vec<(String, String)>,
    unchanged: usize,
    /// Items with points that are in Zotero's trash, or in scope and no longer qualify (no title,
    /// or not a regular item); removed whatever the scope.
    unqualified: Vec<String>,
    /// The deletion check of an unscoped sync.
    deletion: Option<Deletion>,
}

impl DocumentPlan {
    /// How the plan's row marks it: `=` with nothing to do, `+` with points to write only, `~`
    /// with stale points or unqualified items to remove.
    fn change(&self) -> Change {
        match (self.write.is_empty(), self.stale.is_empty() && self.unqualified.is_empty()) {
            (true, true) => Change::Same,
            (false, true) => Change::Add,
            _ => Change::Modify,
        }
    }
}

/// What sync would do with a listing: the classified targets, the report lines of the rows that
/// are no targets, the document plans and the deletion checks of an unscoped sync. Pure: the dry
/// run, the write run and `index status` all classify through it.
pub(crate) struct Classification<'a> {
    planned: Vec<Planned<'a>>,
    /// Rows of skipped attachments and errors of failed listings or lookups, in listing order.
    notes: Vec<Result<Row, String>>,
    failed: usize,
    skipped: usize,
    /// Per index: the attachment deletion check of an unscoped sync.
    deletions: Vec<Option<Deletion>>,
    /// Per index: withdrawn indexed attachments (trashed or excluded, or whose parent is);
    /// removed by every sync.
    withdrawn: Vec<Vec<String>>,
    documents: Vec<DocumentPlan>,
    /// Indexes whose embedding space changed; their attachments are not planned without `update`.
    space_changed: Vec<String>,
}

/// Whether an indexed attachment's points were embedded in another space; points written before
/// `index.space` existed count as matching.
fn space_changed(state: &IndexedState, space: &str) -> bool {
    state.attachments.values().any(|indexed| !indexed.spaces.is_empty() && !indexed.spaces.contains(space))
}

/// The indexed keys that are withdrawn, directly or through their parent, and the indexed state
/// without them, for the absence check.
fn split_withdrawn(
    indexed: &BTreeMap<String, IndexedAttachment>,
    withdrawn: &BTreeMap<String, Withdrawn>,
) -> (Vec<String>, BTreeMap<String, IndexedAttachment>) {
    let (gone, kept): (BTreeMap<_, _>, BTreeMap<_, _>) =
        indexed.iter().map(|(k, v)| (k.clone(), v.clone())).partition(|(key, indexed)| {
            withdrawn.contains_key(key) || indexed.parent.as_ref().is_some_and(|parent| withdrawn.contains_key(parent))
        });
    (gone.into_keys().collect(), kept)
}

/// Whether an item gets a document point: a regular item with a title.
fn documentable(data: &Value) -> bool {
    let regular = data.get("itemType").and_then(Value::as_str).is_some_and(|kind| !NON_DOCUMENT_TYPES.contains(&kind));
    regular && data.get("title").and_then(Value::as_str).is_some_and(|title| !title.trim().is_empty())
}

/// Classifies every listed row and item against the indexes' `states` (aligned with
/// [`Settings::indexes`]); `all` enables the deletion checks.
pub(crate) fn classify_targets<'a>(
    plan: &'a ExtractPlan,
    states: &[IndexedState],
    settings: &Settings<'_>,
    all: bool,
    force: bool,
    update: bool,
) -> Classification<'a> {
    let mut classification = Classification {
        planned: Vec::new(),
        notes: Vec::new(),
        failed: 0,
        skipped: 0,
        deletions: Vec::new(),
        withdrawn: Vec::new(),
        documents: Vec::new(),
        space_changed: Vec::new(),
    };
    let chunk_definitions: Vec<Vec<Value>> =
        settings.indexes.iter().map(|index| settings.attachment_definitions(index)).collect();
    // An index whose points were embedded in another space is planned only with `update`.
    let mut planned_indexes = vec![true; settings.indexes.len()];
    let mut changed_spaces = vec![false; settings.indexes.len()];
    for (position, config) in settings.indexes.iter().enumerate() {
        let changed = states.get(position).is_some_and(|state| space_changed(state, &settings.space(config)));
        changed_spaces[position] = changed;
        if changed && !update {
            planned_indexes[position] = false;
            classification.space_changed.push(config.name.clone());
        }
    }
    for row in &plan.rows {
        let Some(prepared) = &row.prepared else {
            // Rows without a key come from failed listings or lookups; the rest are skipped.
            if row.attachment_key.is_empty() {
                classification.failed += 1;
                classification.notes.push(Err(match (&row.selector, row.status) {
                    (Some(selector), TargetStatus::Unavailable(ITEM_NOT_FOUND)) => {
                        format!("no Zotero item matches '{}'", safe_text(selector))
                    }
                    (Some(selector), _) => format!("looking up item '{}' failed", safe_text(selector)),
                    (None, _) => format!("listing parent {} failed (attachments could not be read)", row.parent_key),
                }));
            } else {
                classification.skipped += 1;
                classification.notes.push(Ok(Row {
                    change: Change::Same,
                    head: plan_head("skip", ""),
                    title: Some(untitled(row.parent_title.as_deref())),
                    tail: format!("[{}] (not an indexable PDF or file unavailable)", row.attachment_key),
                }));
            }
            continue;
        };
        let parent_item = settings.parent_payload(&prepared.parent.data);
        let links = AttachmentLinks::new(settings.library, &prepared.parent.key, &row.attachment_key);
        let parent_hash = index::parent_hash(&parent_item, &links.shared());
        let indexes = settings
            .indexes
            .iter()
            .enumerate()
            .filter(|(position, _)| !chunk_definitions[*position].is_empty() && planned_indexes[*position])
            .map(|(position, config)| {
                let fingerprint = fingerprint_for(prepared, settings, config, chunk_definitions[position].clone());
                let indexed = states.get(position).and_then(|state| state.attachments.get(&row.attachment_key));
                let action = classify(&fingerprint, &parent_hash, indexed);
                IndexAction {
                    index: position,
                    cache_only: action == Action::Reindex && !update,
                    parent_changed: indexed
                        .is_some_and(|indexed| indexed.parent_hashes != BTreeSet::from([parent_hash.clone()])),
                    space_changed: changed_spaces[position],
                    action,
                    fingerprint,
                }
            })
            .collect();
        classification.planned.push(Planned {
            row,
            indexes,
        });
    }
    let selection = Selection::of(plan, all);
    let empty = IndexedState::default();
    for (position, config) in settings.indexes.iter().enumerate() {
        let state = states.get(position).unwrap_or(&empty);
        let has_chunks = !chunk_definitions[position].is_empty();
        let (withdrawn, kept) = split_withdrawn(&state.attachments, &plan.withdrawn);
        classification.deletions.push(
            (all && has_chunks).then(|| plan_deletions(&selection.attachments, &kept, selection.complete, force)),
        );
        classification.withdrawn.push(withdrawn);
        let definitions = settings.document_definitions(config);
        if !definitions.is_empty() {
            classification.documents.push(plan_documents(plan, state, settings, position, definitions, all, force));
        }
    }
    classification
}

fn plan_documents(
    plan: &ExtractPlan,
    state: &IndexedState,
    settings: &Settings<'_>,
    position: usize,
    definitions: Vec<Value>,
    all: bool,
    force: bool,
) -> DocumentPlan {
    let mut documents = DocumentPlan {
        index: position,
        write: Vec::new(),
        stale: Vec::new(),
        unchanged: 0,
        unqualified: Vec::new(),
        deletion: None,
    };
    let (withdrawn, kept) = split_withdrawn(&state.documents, &plan.withdrawn);
    documents.unqualified = withdrawn;
    let mut listed = BTreeSet::new();
    for parent in &plan.parents {
        if !documentable(&parent.data) {
            if state.documents.contains_key(&parent.key) {
                documents.unqualified.push(parent.key.clone());
            }
            continue;
        }
        listed.insert(parent.key.clone());
        let parent_item = settings.parent_payload(&parent.data);
        let links = item_links(settings.library, &parent.key);
        let parent_hash = index::parent_hash(&parent_item, &links);
        let fingerprint = index::document_fingerprint(&DocumentFingerprintInputs {
            item_key: &parent.key,
            parent_hash: &parent_hash,
            payload_version: index::PAYLOAD_VERSION,
            vectors: definitions.clone(),
        });
        match state.documents.get(&parent.key) {
            Some(indexed) if indexed.fingerprints.contains(&fingerprint) => {
                if indexed.fingerprints.len() > 1 {
                    documents.stale.push((parent.key.clone(), fingerprint));
                } else {
                    documents.unchanged += 1;
                }
            }
            _ => documents.write.push(DocumentTarget {
                key: parent.key.clone(),
                parent_item,
                links,
                fingerprint,
            }),
        }
    }
    // The parent listing either succeeded as a whole or failed the run.
    documents.deletion = all.then(|| plan_deletions(&listed, &kept, true, force));
    documents
}

impl<'a> Classification<'a> {
    /// Each listed item's planned state per index, for `index status --tag`.
    pub(crate) fn item_states(
        &self,
        plan: &ExtractPlan,
        states: &[IndexedState],
        settings: &Settings<'_>,
    ) -> ItemStates {
        item_states(plan, &self.planned, &self.documents, states, settings, &Outcomes::new(), &BTreeMap::new())
    }

    /// The listed targets the index at `position` of [`Settings::indexes`] would (re-)embed: not
    /// indexed yet or due for re-indexing.
    pub(crate) fn to_embed(&self, position: usize) -> Vec<&'a TargetRow> {
        self.planned
            .iter()
            .filter(|item| item.indexes.iter().any(|index| index.index == position && index.action.needs_embedding()))
            .map(|item| item.row)
            .collect()
    }

    /// The counts `index status` reports for the index at `position` of [`Settings::indexes`].
    /// Classify with `force` so that the deletion checks count every attachment and item missing
    /// from the listing instead of refusing.
    pub(crate) fn coverage(&self, position: usize) -> Coverage {
        let actions = self
            .planned
            .iter()
            .flat_map(|item| item.indexes.iter().filter(|index| index.index == position).map(|index| index.action));
        let mut coverage =
            Coverage::count(actions, self.skipped, self.failed, self.deletions.get(position).and_then(Option::as_ref));
        coverage.no_longer_in_library = with_removed(coverage.no_longer_in_library, self.withdrawn[position].len());
        coverage.documents = self.documents.iter().find(|plan| plan.index == position).map(|plan| {
            let up_to_date = plan.unchanged + plan.stale.len();
            DocumentCoverage {
                items: up_to_date + plan.write.len(),
                up_to_date,
                to_write: plan.write.len(),
                no_longer_in_library: with_removed(
                    match &plan.deletion {
                        Some(Deletion::Delete(keys)) => Some(keys.len()),
                        Some(Deletion::Refused(count)) => Some(*count),
                        Some(Deletion::IncompleteListing) | None => None,
                    },
                    plan.unqualified.len(),
                ),
            }
        });
        coverage
    }
}

/// An absence count plus `removed` points removed whatever the scope: known once either is.
fn with_removed(absent: Option<usize>, removed: usize) -> Option<usize> {
    match (absent, removed) {
        (absent, 0) => absent,
        (absent, removed) => Some(absent.unwrap_or(0) + removed),
    }
}

/// How much of the selected part of the library one index covers.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(crate) struct Coverage {
    /// Inspected PDF attachments in scope: the sum of the four action counts below.
    pub(crate) pdf_attachments: usize,
    pub(crate) up_to_date: usize,
    pub(crate) reindex: usize,
    pub(crate) update_metadata: usize,
    pub(crate) not_indexed: usize,
    /// Attachments in scope that are not indexable PDFs or whose file is unavailable.
    pub(crate) skipped: usize,
    /// Failed attachment listings or item lookups.
    pub(crate) failed: usize,
    /// Indexed attachments missing from the library listing; only with `--all` and a complete
    /// listing.
    pub(crate) no_longer_in_library: Option<usize>,
    /// `up_to_date` as a percentage of `pdf_attachments`; absent when there are none.
    pub(crate) up_to_date_percent: Option<f64>,
    /// Document points; absent when the index has no document-level vector.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) documents: Option<DocumentCoverage>,
}

/// How many items in scope have a current document point.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DocumentCoverage {
    /// Regular items with a title.
    pub(crate) items: usize,
    pub(crate) up_to_date: usize,
    pub(crate) to_write: usize,
    /// Document points of items missing from the listing; only with `--all`.
    pub(crate) no_longer_in_library: Option<usize>,
}

impl Coverage {
    /// Counts the planned actions; `deletion` is the result of an unforced or forced deletion check.
    pub(crate) fn count(
        actions: impl IntoIterator<Item = Action>,
        skipped: usize,
        failed: usize,
        deletion: Option<&Deletion>,
    ) -> Self {
        let mut summary = Summary::default();
        for action in actions {
            summary.count(action);
        }
        let pdf_attachments = summary.indexed + summary.reindexed + summary.metadata_updated + summary.unchanged;
        let no_longer_in_library = match deletion {
            Some(Deletion::Delete(keys)) => Some(keys.len()),
            Some(Deletion::Refused(count)) => Some(*count),
            Some(Deletion::IncompleteListing) | None => None,
        };
        Self {
            pdf_attachments,
            up_to_date: summary.unchanged,
            reindex: summary.reindexed,
            update_metadata: summary.metadata_updated,
            not_indexed: summary.indexed,
            skipped,
            failed,
            no_longer_in_library,
            up_to_date_percent: (pdf_attachments > 0)
                .then_some(summary.unchanged as f64 * 100.0 / pdf_attachments as f64),
            documents: None,
        }
    }
}

/// The indexed state of a collection, empty while it does not exist. Reads only.
pub(crate) async fn index_state(store: &QdrantStore) -> anyhow::Result<IndexedState> {
    if !store.collection_exists().await? {
        return Ok(IndexedState::default());
    }
    Ok(store.indexed_state().await?)
}

/// Runs a sync (or its dry run) and reports each target through `progress`. `store` is the Qdrant
/// connection; each index uses its own collection on it.
pub(crate) async fn run(
    service: &ExtractService,
    store: &QdrantStore,
    settings: &Settings<'_>,
    selectors: &SelectorUnion,
    mode: Mode<'_>,
    progress: &dyn Progress,
) -> anyhow::Result<Summary> {
    let plan = service.plan(selectors, progress).await.context("listing Zotero targets failed")?;
    let stores: Vec<QdrantStore> =
        settings.indexes.iter().map(|index| store.for_collection(&index.collection)).collect();

    let (dry_run, force, rebuild, update) = match &mode {
        Mode::DryRun {
            force,
            rebuild,
            update,
        } => (true, *force, *rebuild, *update),
        Mode::Write {
            force,
            rebuild,
            update,
            ..
        } => (false, *force, *rebuild, *update),
    };
    let selection = Selection::of(&plan, selectors.all);

    progress.step(Step::ConnectingQdrant);
    // A sync ensures the collections before reading them; a rebuild only reads them, and changes
    // them once it is known to proceed.
    if !dry_run && !rebuild {
        for (index, store) in settings.indexes.iter().zip(&stores) {
            store.ensure_collection(&vector_schema(settings.profiles, index), &index.name).await?;
        }
    }
    progress.step(Step::ReadingCollection);
    let mut states = Vec::with_capacity(stores.len());
    let mut rebuilds = Vec::new();
    for (index, store) in settings.indexes.iter().zip(&stores) {
        if !rebuild {
            states.push(index_state(store).await?);
            continue;
        }
        let status = store.collection_status(&vector_schema(settings.profiles, index)).await?;
        let state = if status.exists {
            store.indexed_state().await?
        } else {
            IndexedState::default()
        };
        let planned = plan_rebuild(status.exists, status.differences, &state, &selection, force);
        states.push(planned.state(state, &selection));
        rebuilds.push(planned);
    }

    let Classification {
        planned,
        notes,
        failed,
        skipped,
        deletions,
        withdrawn,
        documents,
        space_changed,
    } = classify_targets(&plan, &states, settings, selectors.all, force, update || rebuild);
    if !space_changed.is_empty() {
        let message = format!(
            "the embedding models of {} changed: indexed points would not match new ones; --update re-embeds them",
            space_changed.join(", ")
        );
        if !dry_run {
            anyhow::bail!(message);
        }
        progress.log(LogLevel::Warning, &message);
    }
    let gone = &plan.withdrawn;
    let mut summary = Summary {
        failed,
        skipped,
        ..Summary::default()
    };
    for note in &notes {
        match note {
            Ok(row) => progress.row(row),
            Err(error) => progress.log(LogLevel::Error, error),
        }
    }
    for (index, rebuild) in settings.indexes.iter().zip(&rebuilds) {
        progress.row(&rebuild.row(index));
        if let Some(warning) = rebuild.warning(&index.name, dry_run) {
            progress.log(LogLevel::Warning, &warning);
        }
        summary.recreation(rebuild);
    }
    if !dry_run && rebuilds.iter().any(Rebuild::is_refused) {
        anyhow::bail!(
            "rebuild refused: recreating a collection would remove points outside the selection; add --force or \
             widen the selection"
        );
    }

    let Mode::Write {
        embedders,
        cache,
        enricher,
        ..
    } = mode
    else {
        // Dry run: print the plan and the totals only.
        for item in &planned {
            for index in &item.indexes {
                progress.row(&Row {
                    change: index.action.change(),
                    head: plan_head(index.action.label(), &settings.indexes[index.index].name),
                    title: Some(untitled(item.row.parent_title.as_deref())),
                    tail: [
                        format!("[{}]", item.row.attachment_key),
                        index.reason().to_owned(),
                        if index.action.needs_embedding() && !item.row.is_cached() {
                            "(needs extraction)".to_owned()
                        } else {
                            String::new()
                        },
                    ]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                });
                summary.count(index.action);
            }
        }
        for (position, deletion) in deletions.iter().enumerate() {
            let Some(deletion) = deletion else {
                continue;
            };
            let name = &settings.indexes[position].name;
            if let Deletion::Delete(keys) = deletion {
                removal_rows(progress, name, keys, &states[position].attachments, |_| "not in library");
            }
            summary.deletion(deletion, "attachments", name, true, progress);
        }
        for (position, keys) in withdrawn.iter().enumerate() {
            let indexed = &states[position].attachments;
            removal_rows(progress, &settings.indexes[position].name, keys, indexed, withdrawn_reason(gone, indexed));
            summary.deleted += keys.len();
        }
        for plan in &documents {
            let name = &settings.indexes[plan.index].name;
            progress.row(&Row {
                change: plan.change(),
                head: plan_head("documents", name),
                title: None,
                tail: format!(
                    "{} to write, {} with stale points, {} unchanged",
                    plan.write.len(),
                    plan.stale.len(),
                    plan.unchanged
                ),
            });
            summary.documents += plan.write.len();
            summary.deleted += plan.unqualified.len();
            let indexed = &states[plan.index].documents;
            removal_rows(progress, name, &plan.unqualified, indexed, unqualified_reason(gone));
            if let Some(deletion) = &plan.deletion {
                if let Deletion::Delete(keys) = deletion {
                    removal_rows(progress, name, keys, indexed, |_| "document, not in library");
                }
                summary.deletion(deletion, "document points", name, true, progress);
            }
        }
        log_outdated(planned.iter().flat_map(|item| &item.indexes).filter(|index| index.cache_only).count(), progress);
        return Ok(summary);
    };

    // Every selected target of a rebuild is re-indexed, so this check also precedes any rebuild
    // write.
    if planned.iter().any(Planned::needs_extraction) {
        progress.step(Step::CheckingMineru);
        service.ensure_server().await?;
    }
    for ((index, store), rebuild) in settings.indexes.iter().zip(&stores).zip(&rebuilds) {
        let desired = vector_schema(settings.profiles, index);
        match rebuild {
            Rebuild::Recreate {
                ..
            } => store.recreate(&desired, &index.name).await?,
            Rebuild::Create | Rebuild::InPlace => store.ensure_collection(&desired, &index.name).await?,
        }
    }
    for item in planned.iter().filter(|item| item.is_unchanged()) {
        summary.unchanged += item.indexes.len();
    }
    let targets: Vec<(TargetId, &Planned<'_>)> =
        planned.iter().enumerate().filter(|(_, item)| !item.is_unchanged()).collect();
    let weights = weigh(service, &targets, enricher.is_some(), progress).await;
    progress.planned(&weights);

    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let (to_extract, cached): (Vec<_>, Vec<_>) =
        targets.iter().map(|(id, _)| *id).partition(|id| planned[*id].needs_extraction());
    let run = Run {
        service,
        stores: &stores,
        composer: Composer {
            settings,
            vectors: Vectors {
                settings,
                embedders,
                cache,
            },
            enricher,
            progress,
            spent: Mutex::new(Ledger::default()),
        },
        settings,
        planned: &planned,
        rebuilds: &rebuilds,
        pages: weights.iter().map(|weight| (weight.id, weight.pages)).collect(),
        cancel: &cancel,
        progress,
    };
    let mut outcomes = Outcomes::new();
    pipeline::run(
        cached
            .into_iter()
            .map(|id| Job {
                id,
                extracted: None,
            })
            .collect(),
        to_extract,
        settings.mineru.concurrency,
        |id| run.extract(id),
        |job| run.process(job),
        |finished: Finished| {
            let item = &planned[finished.id];
            let (results, enrichment) = match finished.result {
                Ok(written) => (written.indexes, written.enrichment),
                // The target failed before any index was written.
                Err(error) => {
                    let error = format!("{error:#}");
                    let results = item
                        .indexes
                        .iter()
                        .filter(|index| index.action != Action::Unchanged)
                        .map(|index| (index.index, index.action, Err(error.clone())))
                        .collect();
                    (results, None)
                }
            };
            summary.unchanged += item.indexes.iter().filter(|index| index.action == Action::Unchanged).count();
            let outcome = Outcome {
                title: item.row.parent_title.clone().unwrap_or_else(|| "(untitled)".to_owned()),
                attachment_key: item.row.attachment_key.clone(),
                indexes: results
                    .into_iter()
                    .map(|(position, action, result)| {
                        summary.record(action, result.is_ok());
                        // A deferred attachment keeps its planned state: still outdated.
                        if !(action == Action::Deferred && result.is_ok()) {
                            outcomes.insert((item.row.attachment_key.clone(), position), result.is_ok());
                        }
                        IndexOutcome {
                            index: settings.indexes[position].name.clone(),
                            action,
                            result,
                        }
                    })
                    .collect(),
                enrichment,
                elapsed: finished.started.elapsed(),
            };
            let ok = outcome.indexes.iter().all(|index| index.result.is_ok());
            progress.finished(finished.id, ok, Some(&outcome.row()));
        },
    )
    .await;
    listener.abort();

    for (position, deletion) in deletions.iter().enumerate() {
        let Some(deletion) = deletion else {
            continue;
        };
        let name = &settings.indexes[position].name;
        if let Deletion::Delete(keys) = deletion
            && !keys.is_empty()
        {
            stores[position].delete_attachments(keys).await?;
            removal_rows(progress, name, keys, &states[position].attachments, |_| "not in library");
        }
        summary.deletion(deletion, "attachments", name, false, progress);
    }
    for (position, keys) in withdrawn.iter().enumerate() {
        if !keys.is_empty() {
            stores[position].delete_attachments(keys).await?;
            let indexed = &states[position].attachments;
            removal_rows(progress, &settings.indexes[position].name, keys, indexed, withdrawn_reason(gone, indexed));
            summary.deleted += keys.len();
        }
    }
    let mut documents_ok = BTreeMap::new();
    for plan in &documents {
        let name = &settings.indexes[plan.index].name;
        let written = run.write_documents(plan, &stores[plan.index]).await;
        documents_ok.insert(plan.index, written.is_ok());
        match written {
            Ok(written) => {
                if written > 0 || !plan.stale.is_empty() || !plan.unqualified.is_empty() {
                    progress.row(&Row {
                        change: plan.change(),
                        head: plan_head("documents", name),
                        title: None,
                        tail: format!("{} written", crate::format::counted(written as u64, "point")),
                    });
                }
                summary.documents += written;
                summary.deleted += plan.unqualified.len();
                removal_rows(
                    progress,
                    name,
                    &plan.unqualified,
                    &states[plan.index].documents,
                    unqualified_reason(gone),
                );
            }
            Err(error) => {
                progress.log(
                    LogLevel::Error,
                    &format!("{name}: writing document points failed: {}", safe_text(&format!("{error:#}"))),
                );
                summary.failed += 1;
                continue;
            }
        }
        if let Some(deletion) = &plan.deletion {
            if let Deletion::Delete(keys) = deletion
                && !keys.is_empty()
            {
                stores[plan.index].delete_documents(keys).await?;
                removal_rows(progress, name, keys, &states[plan.index].documents, |_| "document, not in library");
            }
            summary.deletion(deletion, "document points", name, false, progress);
        }
    }
    if summary.deferred > 0 {
        progress.log(
            LogLevel::Note,
            &format!(
                "{} deferred: re-indexing needs model requests; `index status` estimates the cost, --update applies it",
                crate::format::count(summary.deferred as u64)
            ),
        );
    }
    summary.spent = run.composer.spent.into_inner().unwrap_or_else(PoisonError::into_inner);
    if settings.tags.states {
        let items = item_states(&plan, &planned, &documents, &states, settings, &outcomes, &documents_ok);
        let written =
            write_state_tags(service.source(), &plan, &items, &settings.tags.names, settings.indexes, progress).await;
        if written > 0 {
            progress.log(
                LogLevel::Note,
                &format!("state tags: {} updated", crate::format::counted(written as u64, "item")),
            );
        }
    }
    Ok(summary)
}

/// What a run did to a target in an index, by attachment key and index position: written or failed.
type Outcomes = BTreeMap<(String, usize), bool>;

/// A planned action as a state tag.
fn planned_state(action: Action) -> State {
    match action {
        Action::Index => State::NotIndexed,
        Action::Reindex => State::Reindex,
        Action::UpdateMetadata => State::StaleMetadata,
        Action::Unchanged => State::Indexed,
        Action::Deferred => State::Reindex,
    }
}

/// Each listed item's state per index: a target's run outcome when it was processed
/// (`outcomes`, `documents_ok` by index position), else its planned action.
fn item_states(
    plan: &ExtractPlan,
    planned: &[Planned<'_>],
    documents: &[DocumentPlan],
    states: &[IndexedState],
    settings: &Settings<'_>,
    outcomes: &Outcomes,
    documents_ok: &BTreeMap<usize, bool>,
) -> ItemStates {
    let mut items = ItemStates::default();
    let name = |position: usize| settings.indexes[position].name.as_str();
    for item in planned {
        for index in &item.indexes {
            let state = match outcomes.get(&(item.row.attachment_key.clone(), index.index)) {
                Some(true) => State::Indexed,
                Some(false) => State::Failed,
                None => planned_state(index.action),
            };
            items.note(&item.row.parent_key, name(index.index), state);
        }
    }
    let chunked: Vec<usize> = (0..settings.indexes.len())
        .filter(|position| !settings.attachment_definitions(&settings.indexes[*position]).is_empty())
        .collect();
    for row in plan.rows.iter().filter(|row| matches!(row.status, TargetStatus::Unavailable(_))) {
        if row.prepared.is_none() && !row.parent_key.is_empty() {
            for position in &chunked {
                items.note(&row.parent_key, name(*position), State::Failed);
            }
        }
    }
    for document in documents {
        let writing: BTreeSet<&str> = document.write.iter().map(|target| target.key.as_str()).collect();
        let stale: BTreeSet<&str> = document.stale.iter().map(|(key, _)| key.as_str()).collect();
        let indexed = states.get(document.index).map(|state| &state.documents);
        for parent in plan.parents.iter().filter(|parent| documentable(&parent.data)) {
            let key = parent.key.as_str();
            let state = match (writing.contains(key), documents_ok.get(&document.index)) {
                (true, Some(true)) | (false, Some(_)) => State::Indexed,
                (true, Some(false)) => State::Failed,
                (true, None) if indexed.is_some_and(|indexed| indexed.contains_key(key)) => State::Reindex,
                (true, None) => State::NotIndexed,
                (false, None) if stale.contains(key) => State::StaleMetadata,
                (false, None) => State::Indexed,
            };
            items.note(key, name(document.index), state);
        }
    }
    items
}

/// Writes the state tags of the listed items whose tags differ (excluded items lose theirs);
/// returns how many items were written. Failures are warnings.
pub(crate) async fn write_state_tags(
    source: &ZoteroDriver,
    plan: &ExtractPlan,
    items: &ItemStates,
    names: &StateNames,
    indexes: &[IndexConfig],
    progress: &dyn Progress,
) -> usize {
    let covered: BTreeSet<&str> = indexes.iter().map(|index| index.name.as_str()).collect();
    let none = BTreeMap::new();
    // Tags are recomputed from the item as read, so each write is conditional on that version:
    // a tag edited in Zotero meanwhile is kept, and the item is reported.
    let patches: Vec<(&str, i64, crate::zotero::generated::zotero_web::types::ItemPatch)> = plan
        .parents
        .iter()
        .map(|parent| (parent, Some(items.of(&parent.key).unwrap_or(&none))))
        .chain(plan.excluded.iter().map(|parent| (parent, None)))
        .filter_map(|(parent, states)| {
            let tags = retag(names, &parent.data, &covered, states)?;
            let patch = serde_json::from_value(serde_json::json!({ "tags": tags })).ok()?;
            Some((parent.key.as_str(), parent.version, patch))
        })
        .collect();
    if patches.is_empty() {
        return 0;
    }
    let service = match source.write_service().await {
        Ok(service) => service,
        Err(error) => {
            progress.log(LogLevel::Warning, &format!("state tags not written: {}", safe_text(&error.to_string())));
            return 0;
        }
    };
    let mut written = 0;
    for (key, version, patch) in patches {
        match service.patch_item(key, version, patch).await {
            Ok(_) => written += 1,
            Err(error) => progress
                .log(LogLevel::Warning, &format!("[{key}] state tags not written: {}", safe_text(&error.to_string()))),
        }
    }
    written
}

/// Rewrites the parent metadata and its hash on an attachment's points.
async fn refresh_parent(
    store: &QdrantStore,
    attachment_key: &str,
    parent_item: &Value,
    links: &AttachmentLinks,
) -> Result<(), crate::semantic::qdrant::QdrantError> {
    store.set_parent(attachment_key, parent_item, links, &index::parent_hash(parent_item, &links.shared())).await
}

/// The dry run's note on outdated attachments that re-index only from the caches.
fn log_outdated(count: usize, progress: &dyn Progress) {
    if count > 0 {
        progress.log(
            LogLevel::Note,
            &format!(
                "{} outdated: re-indexed from the caches, or deferred if that needs model requests (--update)",
                crate::format::count(count as u64)
            ),
        );
    }
}

/// The ledger key of an embedding request.
fn endpoint_key(endpoint: &str, model: &str, index: Option<&str>, vector: Option<&str>) -> Key {
    Key {
        index: index.map(str::to_owned),
        vector: vector.map(str::to_owned),
        kind: Kind::Embedding,
        endpoint: endpoint.to_owned(),
        model: model.to_owned(),
        ..Key::default()
    }
}

/// The targets' weights: pages for the ones to embed, one unit for metadata updates. `enrich`
/// tells whether embedded targets are enriched first.
async fn weigh(
    service: &ExtractService,
    targets: &[(TargetId, &Planned<'_>)],
    enrich: bool,
    progress: &dyn Progress,
) -> Vec<TargetWeight> {
    let embedded: Vec<(TargetId, &TargetRow)> =
        targets.iter().filter(|(_, item)| item.needs_embedding()).map(|(id, item)| (*id, item.row)).collect();
    let counts: BTreeMap<TargetId, PageCount> = service.weigh(&embedded, progress).await.into_iter().collect();
    targets
        .iter()
        .map(|(id, item)| {
            let count = counts.get(id).copied().unwrap_or(PageCount::exact(1));
            TargetWeight {
                id: *id,
                pages: count.pages,
                estimated: count.estimated,
                bytes: item.row.byte_length,
                extract: item.needs_extraction(),
                enrich: enrich && item.needs_embedding(),
                embed: item.needs_embedding(),
            }
        })
        .collect()
}

fn fingerprint_for(prepared: &Prepared, settings: &Settings<'_>, index: &IndexConfig, vectors: Vec<Value>) -> String {
    let freshness = &prepared.metadata.freshness;
    let md5 = freshness.md5.map(hex::encode);
    index::fingerprint(&FingerprintInputs {
        attachment_key: &freshness.attachment_key,
        md5: md5.as_deref(),
        tier: settings.mineru.tier.as_str(),
        ocr_mode: settings.mineru.ocr_mode.as_str(),
        chunker_version: CHUNKER_VERSION,
        chunking: &index.chunking,
        payload_version: index::PAYLOAD_VERSION,
        enrichment: settings.enrichment.map(EnrichmentConfig::fingerprint_value),
        vectors,
    })
}

/// What one target's writes produced: per index (position, action, point count or error).
struct Written {
    indexes: Vec<(usize, Action, Result<usize, String>)>,
    enrichment: Option<EnrichStats>,
}

/// A target on its way to the processing lane.
struct Job {
    id: TargetId,
    /// When the extraction lane started the target; `None` for cached targets.
    extracted: Option<Instant>,
}

/// A target's end: what it wrote, or why it failed as a whole.
struct Finished {
    id: TargetId,
    started: Instant,
    result: anyhow::Result<Written>,
}

/// Computes vector values: dense ones through the embedding cache, then the endpoint; BM25 ones as
/// text for Qdrant.
struct Vectors<'a> {
    settings: &'a Settings<'a>,
    embedders: &'a BTreeMap<String, EmbeddingClient>,
    cache: &'a EmbeddingCache,
}

/// A vector's value for one text and what it cost to make (unknown for BM25 values, which Qdrant
/// computes).
type Computed = Option<(VectorValue, VectorUsage)>;

impl Vectors<'_> {
    /// The vector's value for each text (`None` stays `None`), grouped as given: one cache entry
    /// per group; and what the requests spent. `progress` hears of the texts taken from the cache
    /// and of every request.
    async fn values(
        &self,
        vector: &VectorConfig,
        groups: Vec<Vec<Option<String>>>,
        progress: &(dyn Fn(Batch) + Sync),
        cache_only: bool,
    ) -> anyhow::Result<(Vec<Vec<Computed>>, Tally)> {
        let embedding = match &vector.kind {
            VectorKind::Bm25(config) => {
                let values = groups
                    .into_iter()
                    .map(|group| {
                        group
                            .into_iter()
                            .map(|text| {
                                text.map(|text| {
                                    let value = VectorValue::Bm25 {
                                        text,
                                        config: config.clone(),
                                    };
                                    (value, VectorUsage::default())
                                })
                            })
                            .collect()
                    })
                    .collect();
                return Ok((values, Tally::default()));
            }
            VectorKind::Dense {
                embedding,
            } => embedding,
        };
        let endpoint = self.settings.profiles.embeddings.get(embedding).context("undefined embedding endpoint")?;
        let client = self.embedders.get(embedding).with_context(|| format!("no client for embeddings.{embedding}"))?;
        // An image vector's inputs are data URLs, embedded without the document prefix.
        let (images, prefix) = (vector.is_image(), endpoint.document_prefix.as_str());
        let texts: Vec<Vec<String>> = groups.iter().map(|group| cache_texts(group, images, prefix)).collect();
        let vector_id = embedding_cache::vector_id(&endpoint.identity());
        let (entries, spent) =
            embed_cached(self.cache, &vector_id, client, texts, images, progress, cache_only).await?;
        let values = groups
            .into_iter()
            .zip(entries)
            .map(|(group, entry)| {
                let mut computed = entry.vectors.into_iter().zip(entry.usage.into_iter().map(|usage| {
                    // The cache keeps one token count; an image vector's are image tokens.
                    if images {
                        VectorUsage {
                            tokens: None,
                            image_tokens: usage.tokens.or(usage.image_tokens),
                            cost: usage.cost,
                        }
                    } else {
                        usage
                    }
                }));
                group
                    .into_iter()
                    .map(|text| {
                        text.and_then(|_| computed.next()).map(|(vector, usage)| (VectorValue::Dense(vector), usage))
                    })
                    .collect()
            })
            .collect();
        Ok((values, spent))
    }
}

/// A group's texts as they are sent and cached: data URLs for an image vector, else each text after
/// the endpoint's document prefix.
fn cache_texts(group: &[Option<String>], images: bool, prefix: &str) -> Vec<String> {
    group
        .iter()
        .flatten()
        .map(|text| {
            if images {
                text.clone()
            } else {
                format!("{prefix}{text}")
            }
        })
        .collect()
}

/// What re-indexing one attachment would still request, judged from its cached MinerU result and
/// the caches alone: per index (a position in [`Settings::indexes`]) and enrichment target, the
/// requests without a cached answer; per index and dense vector, the texts to embed (none when
/// they are cached).
#[derive(Debug, Default)]
pub(crate) struct Pending {
    pub(crate) enrichment: BTreeMap<(usize, Target), usize>,
    pub(crate) vectors: BTreeMap<(usize, String), usize>,
}

/// [`Pending`] for `row` in the `indexes` that would re-embed it. Sends nothing; blocking (parses,
/// chunks and reads cache files).
pub(crate) fn pending(
    settings: &Settings<'_>,
    cache_dir: &std::path::Path,
    row: &TargetRow,
    structured: &[u8],
    images: &BTreeMap<String, Vec<u8>>,
    indexes: &[usize],
) -> anyhow::Result<Pending> {
    let prepared = row.prepared.as_ref().context("target was not inspected")?;
    let parsed = document::parse(structured)?;
    let parent_item = settings.parent_payload(&prepared.parent.data);
    let links = AttachmentLinks::new(settings.library, &prepared.parent.key, &row.attachment_key);
    let target = TargetContext {
        attachment_key: &row.attachment_key,
        title: prepared.parent.title().unwrap_or_default(),
        parent_item: &parent_item,
        attachment: attachment_payload(&prepared.metadata.data),
        links: &links,
    };
    let cache = EmbeddingCache::new(cache_dir);
    let embedders = BTreeMap::new();
    let composer = Composer {
        settings,
        vectors: Vectors {
            settings,
            embedders: &embedders,
            cache: &cache,
        },
        enricher: None,
        progress: &crate::semantic::progress::NoProgress,
        spent: Mutex::default(),
    };
    let mut chunkings: Vec<(&ChunkingConfig, Vec<usize>)> = Vec::new();
    for &index in indexes {
        let chunking = &settings.indexes[index].chunking;
        match chunkings.iter_mut().find(|(config, _)| *config == chunking) {
            Some((_, members)) => members.push(index),
            None => chunkings.push((chunking, vec![index])),
        }
    }
    let mut pending = Pending::default();
    for (chunking, members) in chunkings {
        let Paper {
            mut chunks,
            sections,
        } = chunk_paper(&parsed, chunking);
        if let Some(config) = settings.enrichment {
            let counts = crate::semantic::enrich::fill_from_cache(
                config,
                cache_dir,
                target.title,
                &mut chunks,
                &sections,
                images,
            );
            for &index in &members {
                for (target, missing) in &counts {
                    pending.enrichment.insert((index, *target), *missing);
                }
            }
        }
        for &index in &members {
            for (vector, texts) in composer.inputs(&settings.indexes[index], &chunks, images, &target).vectors {
                let (
                    VectorKind::Dense {
                        ..
                    },
                    Some(endpoint),
                ) = (&vector.kind, settings.profiles.endpoint(vector))
                else {
                    continue;
                };
                let texts = cache_texts(&texts, vector.is_image(), &endpoint.document_prefix);
                let vector_id = embedding_cache::vector_id(&endpoint.identity());
                let cached = texts.is_empty()
                    || cache.get(&vector_id, &embedding_cache::content_id(&texts), texts.len()).is_some();
                pending.vectors.insert(
                    (index, vector.name.clone()),
                    if cached {
                        0
                    } else {
                        texts.len()
                    },
                );
            }
        }
    }
    Ok(pending)
}

/// Dense vectors and their usage for each group of texts (of image data URLs when `images`): from
/// the cache, else from the endpoint (one batched call for every missing group), then cached; with
/// what the call spent. A cache write failure only costs a later call. With `cache_only`, a miss is
/// [`Deferred`] and nothing is requested.
async fn embed_cached(
    cache: &EmbeddingCache,
    vector_id: &str,
    client: &EmbeddingClient,
    groups: Vec<Vec<String>>,
    images: bool,
    progress: &(dyn Fn(Batch) + Sync),
    cache_only: bool,
) -> anyhow::Result<(Vec<Entry>, Tally)> {
    let ids: Vec<String> = groups.iter().map(|group| embedding_cache::content_id(group)).collect();
    let lookup = {
        let (cache, vector_id, ids) = (cache.clone(), vector_id.to_owned(), ids.clone());
        let counts: Vec<usize> = groups.iter().map(Vec::len).collect();
        tokio::task::spawn_blocking(move || {
            ids.iter()
                .zip(counts)
                .map(|(id, count)| {
                    if count == 0 {
                        Some(Entry::default())
                    } else {
                        cache.get(&vector_id, id, count)
                    }
                })
                .collect::<Vec<_>>()
        })
        .await
        .context("embedding cache task failed")?
    };
    let missing: Vec<usize> = lookup.iter().enumerate().filter(|(_, hit)| hit.is_none()).map(|(at, _)| at).collect();
    let cached: usize = groups.iter().zip(&lookup).filter(|(_, hit)| hit.is_some()).map(|(group, _)| group.len()).sum();
    if cached > 0 {
        progress(Batch::Cached(cached));
    }
    if missing.is_empty() {
        return Ok((lookup.into_iter().flatten().collect(), Tally::default()));
    }
    if cache_only {
        return Err(Deferred.into());
    }
    let texts: Vec<String> = missing.iter().flat_map(|at| groups[*at].iter().cloned()).collect();
    let embedded = if images {
        client.embed_images(&texts, progress).await?
    } else {
        client.embed_with(&texts, progress).await?
    };
    let mut fresh = embedded.vectors.into_iter().zip(embedded.shares);
    let mut results = lookup;
    let mut written = Vec::new();
    for at in missing {
        let (vectors, usage): (Vec<Vec<f32>>, Vec<VectorUsage>) = fresh.by_ref().take(groups[at].len()).unzip();
        let entry = Entry {
            vectors,
            usage,
        };
        written.push((ids[at].clone(), entry.clone()));
        results[at] = Some(entry);
    }
    let (cache, vector_id) = (cache.clone(), vector_id.to_owned());
    let stored = tokio::task::spawn_blocking(move || {
        written.iter().try_for_each(|(id, entry)| cache.put(&vector_id, id, entry))
    })
    .await
    .context("embedding cache task failed")?;
    if let Err(error) = stored {
        tracing::warn!(%error, "embedding cache write failed");
    }
    let entries: anyhow::Result<Vec<Entry>> =
        results.into_iter().map(|entry| entry.context("embedding count mismatch")).collect();
    Ok((entries?, embedded.spent))
}

/// Builds point sets: chunks, enrichment and vector values.
struct Composer<'a> {
    settings: &'a Settings<'a>,
    vectors: Vectors<'a>,
    enricher: Option<&'a Enricher>,
    progress: &'a dyn Progress,
    /// What the run's requests spent, shared by the targets in flight.
    spent: Mutex<Ledger>,
}

impl Composer<'_> {
    fn record(&self, key: Key, tally: &Tally) {
        if !tally.is_empty() {
            self.progress.spent(&key, tally);
        }
        self.spent.lock().unwrap_or_else(PoisonError::into_inner).record(key, tally);
    }

    /// Computes a vector's values and records what they spent under the index and vector.
    async fn values(
        &self,
        index: &IndexConfig,
        vector: &VectorConfig,
        groups: Vec<Vec<Option<String>>>,
        progress: &(dyn Fn(Batch) + Sync),
        cache_only: bool,
    ) -> anyhow::Result<Vec<Vec<Computed>>> {
        let (values, spent) = self.vectors.values(vector, groups, progress, cache_only).await?;
        if let (
            VectorKind::Dense {
                embedding,
            },
            Some(endpoint),
        ) = (&vector.kind, self.settings.profiles.endpoint(vector))
        {
            self.record(endpoint_key(embedding, &endpoint.model, Some(&index.name), Some(&vector.name)), &spent);
        }
        Ok(values)
    }

    /// Chunks the target once per distinct chunking of the `indexes` to (re-)embed, enriches each
    /// chunk set, and builds each index's complete point set. A failure fails only the indexes
    /// that depend on it.
    async fn embed<'i>(
        &self,
        id: TargetId,
        structured: Vec<u8>,
        images: &BTreeMap<String, Vec<u8>>,
        target: &TargetContext<'_>,
        indexes: &[&'i IndexAction],
    ) -> anyhow::Result<(Vec<(&'i IndexAction, anyhow::Result<Vec<Point>>)>, Option<EnrichStats>)> {
        let progress = self.progress;
        let mut chunkings: Vec<(ChunkingConfig, Vec<&'i IndexAction>)> = Vec::new();
        for index in indexes {
            let chunking = &self.settings.indexes[index.index].chunking;
            match chunkings.iter_mut().find(|(config, _)| config == chunking) {
                Some((_, members)) => members.push(index),
                None => chunkings.push((chunking.clone(), vec![index])),
            }
        }
        progress.stage(id, Stage::Chunk);
        let configs: Vec<ChunkingConfig> = chunkings.iter().map(|(config, _)| config.clone()).collect();
        let (chunk_sets, producer_version) = tokio::task::spawn_blocking(move || {
            document::parse(&structured).map(|parsed| {
                let sets: Vec<Paper> = configs.iter().map(|config| chunk_paper(&parsed, config)).collect();
                (sets, parsed.producer_version)
            })
        })
        .await
        .context("chunking task failed")??;
        let mut results = Vec::new();
        let mut enrichment: Option<EnrichStats> = None;
        for ((_, members), paper) in chunkings.into_iter().zip(chunk_sets) {
            let Paper {
                mut chunks,
                sections,
            } = paper;
            let prepared: anyhow::Result<Vec<BTreeMap<Target, EnrichmentUsage>>> = async {
                if chunks.is_empty() {
                    // Leaves the attachment's existing points untouched.
                    return Err(no_chunks(self.settings.mineru).into());
                }
                // A failed enrichment fails the indexes before anything is written.
                let Some(enricher) = self.enricher else {
                    return Ok(Vec::new());
                };
                progress.stage(id, Stage::Enrich);
                let cache_only = members.iter().all(|index| index.cache_only);
                let enriched = enricher
                    .enrich(target.title, &mut chunks, &sections, images, id, progress, cache_only)
                    .await
                    .map_err(|error| match error {
                        EnrichError::Deferred => anyhow::Error::new(Deferred),
                        error => anyhow::Error::new(error).context("enrichment failed"),
                    })?;
                for dropped in &enriched.dropped {
                    progress.log(
                        LogLevel::Note,
                        &format!("[{}] {dropped}: answer hit max_output_tokens; dropped", target.attachment_key),
                    );
                }
                let total = enrichment.get_or_insert_default();
                total.requests += enriched.stats.requests;
                total.cache_hits += enriched.stats.cache_hits;
                // Indexes sharing a chunking share its enrichment: it is spent for the first.
                if let (Some(first), Some(config)) = (members.first(), self.settings.enrichment) {
                    for (target, spent) in &enriched.spent {
                        let Some(model) = config.targets.get(target).map(|target| &target.model) else {
                            continue;
                        };
                        let key = Key {
                            index: Some(self.settings.indexes[first.index].name.clone()),
                            vector: Some(target.as_str().to_owned()),
                            kind: Kind::Enrichment,
                            endpoint: model.name.clone(),
                            model: model.model.clone(),
                            ..Key::default()
                        };
                        self.record(key, spent);
                    }
                }
                Ok(enriched.usage)
            }
            .await;
            let enrichment_usage = match prepared {
                Ok(usage) => usage,
                Err(error) => {
                    let deferred = is_deferred(&error);
                    let error = format!("{error:#}");
                    results.extend(members.into_iter().map(|index| {
                        let error = if deferred {
                            anyhow::Error::new(Deferred)
                        } else {
                            anyhow::anyhow!(error.clone())
                        };
                        (index, Err(error))
                    }));
                    continue;
                }
            };
            let inputs: Vec<Inputs<'_>> = members
                .iter()
                .map(|index| self.inputs(&self.settings.indexes[index.index], &chunks, images, target))
                .collect();
            queue_embedding(id, &inputs, progress);
            for (index, inputs) in members.into_iter().zip(inputs) {
                let points = self
                    .points(id, index, &chunks, inputs, &enrichment_usage, producer_version.as_deref(), target)
                    .await;
                results.push((index, points));
            }
        }
        Ok((results, enrichment))
    }

    /// A chunk vector's text for `chunk`, within the endpoint's `max_input_tokens`; the run notes
    /// context lines left out to fit.
    fn chunk_input(&self, vector: &VectorConfig, chunk: &Chunk, target: &TargetContext<'_>) -> Option<String> {
        let limit = self.settings.profiles.endpoint(vector).and_then(|endpoint| endpoint.max_input_tokens);
        let (text, left) = vector.chunk_text_within(target.title, target.abstract_note(), chunk, limit);
        if left > 0 {
            self.progress.log(
                LogLevel::Note,
                &format!(
                    "[{}] chunk {}: {left} context lines left out of its {} vector to fit max_input_tokens",
                    target.attachment_key, chunk.ordinal, vector.name
                ),
            );
        }
        text
    }

    /// An image vector's input for `element`, unless its image is over the endpoint's
    /// `max_image_pixels` or `max_image_bytes`: such an element gets no image vector, and the run
    /// notes it.
    fn image_input(
        &self,
        vector: &VectorConfig,
        element: &Element,
        images: &BTreeMap<String, Vec<u8>>,
        target: &TargetContext<'_>,
    ) -> Option<String> {
        let endpoint = self.settings.profiles.endpoint(vector);
        let image = element.image.as_deref().and_then(|name| images.get(name));
        let over = endpoint.zip(image).and_then(|(endpoint, bytes)| {
            let (pixels, size) = (image_pixels(bytes), bytes.len() as u64);
            match (endpoint.max_image_pixels, pixels) {
                (Some(limit), Some(pixels)) if pixels > limit => Some(format!(
                    "{} pixels is over max_image_pixels ({})",
                    crate::format::count(pixels),
                    crate::format::count(limit)
                )),
                _ => endpoint.max_image_bytes.filter(|&limit| size > limit).map(|limit| {
                    format!("{} is over max_image_bytes ({})", crate::format::bytes(size), crate::format::bytes(limit))
                }),
            }
        });
        if let Some(over) = over {
            let kind = format!("{:?}", element.kind).to_lowercase();
            let name = element.labels.first().map_or(kind.clone(), |label| format!("{kind} {label}"));
            self.progress.log(
                LogLevel::Note,
                &format!("[{}] {name}: image of {over}; no {} vector", target.attachment_key, vector.name),
            );
            return None;
        }
        vector.image_input(element, images)
    }

    /// An index's point sources for a target, a source per chunk and, when one of its vectors
    /// embeds elements, per element; and per vector what each source embeds (an image data URL,
    /// for image vectors; nothing when the vector selects nothing). `images` are the result's
    /// images.
    fn inputs<'s>(
        &'s self,
        config: &'s IndexConfig,
        chunks: &'s [Chunk],
        images: &BTreeMap<String, Vec<u8>>,
        target: &TargetContext<'_>,
    ) -> Inputs<'s> {
        let vectors = self.settings.attachment_vectors(config);
        let mut sources: Vec<Source<'s>> = chunks.iter().map(Source::Chunk).collect();
        if vectors.iter().any(|vector| vector.level().is_element()) {
            sources.extend(
                chunks
                    .iter()
                    .flat_map(|chunk| chunk.elements.iter().map(move |element| Source::Element(chunk, element))),
            );
        }
        let (title, abstract_note) = (target.title, target.abstract_note());
        let vectors = vectors
            .into_iter()
            .map(|vector| {
                let texts = sources
                    .iter()
                    .map(|source| match source {
                        Source::Chunk(chunk) => self.chunk_input(vector, chunk, target),
                        Source::Element(_, element) if vector.is_image() => {
                            self.image_input(vector, element, images, target)
                        }
                        Source::Element(chunk, element) => vector.element_text(title, abstract_note, chunk, element),
                    })
                    .collect();
                (vector, texts)
            })
            .collect();
        Inputs {
            sources,
            vectors,
        }
    }

    /// One index's points for a target from its [`Inputs`]: a point per source that one of the
    /// index's vectors embeds; one whose every vector selects nothing gets no point. `enrichment`
    /// is what each chunk's enrichment cost (empty without enrichment); a chunk's element
    /// descriptions count for it.
    #[allow(clippy::too_many_arguments)]
    async fn points(
        &self,
        id: TargetId,
        index: &IndexAction,
        chunks: &[Chunk],
        inputs: Inputs<'_>,
        enrichment: &[BTreeMap<Target, EnrichmentUsage>],
        producer_version: Option<&str>,
        target: &TargetContext<'_>,
    ) -> anyhow::Result<Vec<Point>> {
        let progress = self.progress;
        let config = &self.settings.indexes[index.index];
        let Inputs {
            sources,
            vectors,
        } = inputs;
        let mut values: Vec<Valued> = vec![Valued::default(); sources.len()];
        progress.stage(id, Stage::Embed);
        for (vector, texts) in vectors {
            if let VectorKind::Dense {
                embedding,
            } = &vector.kind
            {
                progress.embedding(id, embedding);
            }
            let report = |batch: Batch| match batch {
                Batch::Cached(count) => progress.reused(id, Lane::Embed, count as u64),
                Batch::Sent(count) => progress.working(id, Lane::Embed, count as u64),
                Batch::Embedded(count) => progress.advance(id, Lane::Embed, count as u64),
            };
            let computed = self
                .values(config, vector, vec![texts], &report, index.cache_only)
                .await
                .with_context(|| format!("vector {}", vector.name))?;
            for (slot, value) in values.iter_mut().zip(computed.into_iter().flatten()) {
                slot.insert(&vector.name, value);
            }
        }
        let indexed_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let library = self.settings.library;
        let fingerprint = index.fingerprint.as_str();
        let space = self.settings.space(config);
        Ok(sources
            .iter()
            .zip(values)
            .filter(|(_, valued)| !valued.vectors.is_empty())
            .map(|(source, valued)| {
                let spent = match source {
                    Source::Chunk(chunk) => enrichment.get(chunk.ordinal),
                    Source::Element(..) => None,
                };
                let usage = usage::point_usage(&valued.usage, spent.unwrap_or(&BTreeMap::new()));
                let (Source::Chunk(chunk) | Source::Element(chunk, _)) = source;
                // An element belongs to the chunk holding it: one group key for both.
                let chunk_id = index::point_id(library, target.attachment_key, fingerprint, chunk.ordinal);
                let stamp = IndexStamp {
                    fingerprint,
                    indexed_at: &indexed_at,
                    usage: &usage,
                    chunk_id: Some(&chunk_id),
                    space: Some(&space),
                };
                let (parent, attachment, links) = (target.parent_item, &target.attachment, target.links);
                let (id, payload) = match source {
                    Source::Chunk(chunk) => (
                        chunk_id.clone(),
                        index::compose_payload(
                            parent,
                            attachment,
                            links,
                            chunk,
                            chunks.len(),
                            producer_version,
                            &stamp,
                        ),
                    ),
                    Source::Element(chunk, element) => (
                        index::element_point_id(library, target.attachment_key, fingerprint, element.ordinal),
                        index::compose_element_payload(parent, attachment, links, chunk, element, &stamp),
                    ),
                };
                Point {
                    id,
                    payload,
                    vectors: valued.vectors,
                }
            })
            .collect())
    }

    /// One index's document points for `targets`: one per item that one of the index's document
    /// vectors embeds.
    async fn document_points(&self, config: &IndexConfig, targets: &[DocumentTarget]) -> anyhow::Result<Vec<Point>> {
        let mut values: Vec<Valued> = vec![Valued::default(); targets.len()];
        for vector in self.settings.vectors_at(config, Level::Document) {
            let groups: Vec<Vec<Option<String>>> =
                targets.iter().map(|target| vec![vector.document_text(&target.parent_item)]).collect();
            let computed = self
                .values(config, vector, groups, &|_| {}, false)
                .await
                .with_context(|| format!("vector {}", vector.name))?;
            for (slot, value) in values.iter_mut().zip(computed.into_iter().flatten()) {
                slot.insert(&vector.name, value);
            }
        }
        let indexed_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        Ok(targets
            .iter()
            .zip(values)
            .filter(|(_, valued)| !valued.vectors.is_empty())
            .map(|(target, valued)| {
                let usage = usage::point_usage(&valued.usage, &BTreeMap::new());
                Point {
                    id: index::document_point_id(self.settings.library, &target.key, &target.fingerprint),
                    payload: index::compose_document_payload(
                        &target.parent_item,
                        &target.links,
                        &IndexStamp {
                            fingerprint: &target.fingerprint,
                            indexed_at: &indexed_at,
                            usage: &usage,
                            chunk_id: None,
                            space: None,
                        },
                    ),
                    vectors: valued.vectors,
                }
            })
            .collect())
    }
}

/// One attachment's points and its parent item's document point in the first of
/// `settings.indexes`, composed as a sync run composes them (chunking, enrichment, embedding), all
/// with `fingerprint`. `parent` and `attachment` are Zotero item data. For the pipeline snapshots.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn compose_points(
    settings: &Settings<'_>,
    embedders: &BTreeMap<String, EmbeddingClient>,
    cache: &EmbeddingCache,
    enricher: Option<&Enricher>,
    structured: &[u8],
    images: &BTreeMap<String, Vec<u8>>,
    parent: &Value,
    attachment: &Value,
    fingerprint: &str,
) -> anyhow::Result<Vec<Point>> {
    let composer = Composer {
        settings,
        vectors: Vectors {
            settings,
            embedders,
            cache,
        },
        enricher,
        progress: &crate::semantic::progress::NoProgress,
        spent: Mutex::default(),
    };
    let key = |data: &Value| data.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
    let (parent_key, attachment_key) = (key(parent), key(attachment));
    let parent_item = settings.parent_payload(parent);
    let links = AttachmentLinks::new(settings.library, &parent_key, &attachment_key);
    let target = TargetContext {
        attachment_key: &attachment_key,
        title: parent.get("title").and_then(Value::as_str).unwrap_or_default(),
        parent_item: &parent_item,
        attachment: attachment_payload(attachment),
        links: &links,
    };
    let action = IndexAction {
        index: 0,
        fingerprint: fingerprint.to_owned(),
        action: Action::Index,
        cache_only: false,
        parent_changed: false,
        space_changed: false,
    };
    let (results, _) = composer.embed(0, structured.to_vec(), images, &target, &[&action]).await?;
    let mut points = results.into_iter().next().context("one index")?.1?;
    let document = DocumentTarget {
        links: item_links(settings.library, &parent_key),
        key: parent_key,
        parent_item: parent_item.clone(),
        fingerprint: fingerprint.to_owned(),
    };
    points.extend(composer.document_points(&settings.indexes[0], &[document]).await?);
    Ok(points)
}

/// What one attachment-level point is made from.
enum Source<'a> {
    Chunk(&'a Chunk),
    /// An element and the chunk holding it.
    Element(&'a Chunk, &'a Element),
}

/// What one index embeds for a target: its point sources and, per vector, each source's input.
struct Inputs<'a> {
    sources: Vec<Source<'a>>,
    vectors: Vec<(&'a VectorConfig, Vec<Option<String>>)>,
}

/// Queues a target's embedding inputs in every index at once, per endpoint, so that its total is
/// known before the first request.
fn queue_embedding(id: TargetId, inputs: &[Inputs<'_>], progress: &dyn Progress) {
    let mut by_endpoint: BTreeMap<&str, u64> = BTreeMap::new();
    for (vector, texts) in inputs.iter().flat_map(|inputs| &inputs.vectors) {
        if let VectorKind::Dense {
            embedding,
        } = &vector.kind
        {
            *by_endpoint.entry(embedding.as_str()).or_default() += texts.iter().flatten().count() as u64;
        }
    }
    for (endpoint, units) in by_endpoint {
        progress.embedding(id, endpoint);
        progress.queued(id, Lane::Embed, units);
    }
}

/// One point's vector values and their usage, by vector name.
#[derive(Debug, Clone, Default)]
struct Valued {
    vectors: BTreeMap<String, VectorValue>,
    usage: BTreeMap<String, VectorUsage>,
}

impl Valued {
    fn insert(&mut self, vector: &str, computed: Computed) {
        if let Some((value, usage)) = computed {
            self.vectors.insert(vector.to_owned(), value);
            self.usage.insert(vector.to_owned(), usage);
        }
    }
}

/// The services and plan one write run shares between its targets.
struct Run<'a> {
    service: &'a ExtractService,
    /// One per index, aligned with [`Settings::indexes`].
    stores: &'a [QdrantStore],
    composer: Composer<'a>,
    settings: &'a Settings<'a>,
    planned: &'a [Planned<'a>],
    /// Per index, when rebuilding: an in-place index deletes a target's points before writing it.
    rebuilds: &'a [Rebuild],
    /// The weighed pages of each target, for MinerU's parse timeout.
    pages: BTreeMap<TargetId, u32>,
    cancel: &'a CancellationToken,
    progress: &'a dyn Progress,
}

/// The payload inputs of one target.
struct TargetContext<'a> {
    attachment_key: &'a str,
    /// The parent item's title, used by enrichment prompts and context lines.
    title: &'a str,
    parent_item: &'a Value,
    attachment: Value,
    links: &'a AttachmentLinks,
}

impl TargetContext<'_> {
    fn abstract_note(&self) -> &str {
        self.parent_item.get("abstractNote").and_then(Value::as_str).unwrap_or_default()
    }
}

impl Run<'_> {
    fn failed(&self, id: TargetId, started: Instant, error: anyhow::Error) -> Finished {
        Finished {
            id,
            started,
            result: Err(error),
        }
    }

    /// The extraction lane's work: extract the target into the cache, or end it.
    async fn extract(&self, id: TargetId) -> Result<Job, Finished> {
        let started = Instant::now();
        let row = self.planned[id].row;
        if self.cancel.is_cancelled() {
            return Err(self.failed(id, started, anyhow::anyhow!("cancelled before this target")));
        }
        let prepared = row
            .prepared
            .as_ref()
            .ok_or_else(|| self.failed(id, started, anyhow::anyhow!("target was not inspected")))?;
        self.progress.started(id, &row.label());
        let pages = self.pages.get(&id).copied().unwrap_or(1);
        match self.service.extract_target(id, prepared, pages, self.cancel, self.progress).await {
            Ok(_) => Ok(Job {
                id,
                extracted: Some(started),
            }),
            Err(error) => Err(self.failed(id, started, error.into())),
        }
    }

    /// The processing lane's work: everything after extraction.
    async fn process(&self, job: Job) -> Finished {
        let item = &self.planned[job.id];
        let started = job.extracted.unwrap_or_else(|| {
            self.progress.started(job.id, &item.row.label());
            Instant::now()
        });
        let result = if self.cancel.is_cancelled() {
            Err(anyhow::anyhow!("cancelled before this target"))
        } else {
            self.write(job.id, item).await
        };
        Finished {
            id: job.id,
            started,
            result,
        }
    }

    /// Performs the target's writes in every index. Each index's points are upserted only after
    /// all of them are embedded; an interruption before that writes nothing.
    async fn write(&self, id: TargetId, item: &Planned<'_>) -> anyhow::Result<Written> {
        let attachment_key = item.row.attachment_key.as_str();
        let prepared = item.row.prepared.as_ref().context("target was not inspected")?;
        let parent_item = self.settings.parent_payload(&prepared.parent.data);
        let links = AttachmentLinks::new(self.settings.library, &prepared.parent.key, attachment_key);
        let target = TargetContext {
            attachment_key,
            title: prepared.parent.title().unwrap_or_default(),
            parent_item: &parent_item,
            attachment: attachment_payload(&prepared.metadata.data),
            links: &links,
        };
        let progress = self.progress;
        let embedding: Vec<&IndexAction> = item.indexes.iter().filter(|index| index.action.needs_embedding()).collect();
        let (points, enrichment) = if embedding.is_empty() {
            (Vec::new(), None)
        } else if item.is_cache_only() && !item.row.is_cached() {
            // Without a cached result, re-indexing needs MinerU.
            (embedding.iter().map(|index| (*index, Err(Deferred.into()))).collect(), None)
        } else {
            let embedded = async {
                progress.stage(id, Stage::Read);
                let structured = self.service.read_cached(prepared).await?;
                let images = if self.settings.needs_images() {
                    self.service.read_cached_images(prepared).await?
                } else {
                    BTreeMap::new()
                };
                self.composer.embed(id, structured, &images, &target, &embedding).await
            };
            tokio::select! {
                embedded = embedded => embedded?,
                () = self.cancel.cancelled() => anyhow::bail!("cancelled"),
            }
        };
        progress.stage(id, Stage::Write);
        let mut results = Vec::new();
        for (index, result) in points {
            let store = &self.stores[index.index];
            if let Err(error) = &result
                && is_deferred(error)
            {
                // The old points stay; only changed parent metadata is refreshed.
                let refreshed = if index.parent_changed {
                    refresh_parent(store, attachment_key, &parent_item, &links)
                        .await
                        .map(|()| 0)
                        .map_err(|error| format!("{error:#}"))
                } else {
                    Ok(0)
                };
                results.push((index.index, Action::Deferred, refreshed));
                continue;
            }
            let written = async {
                let points = result?;
                let count = points.len();
                if self.rebuilds.get(index.index) == Some(&Rebuild::InPlace) {
                    store.delete_attachments(&[attachment_key.to_owned()]).await?;
                }
                if !points.is_empty() {
                    store.upsert(points).await?;
                }
                store.delete_stale(attachment_key, &index.fingerprint).await?;
                anyhow::Ok(count)
            };
            results.push((index.index, index.action, written.await.map_err(|error| format!("{error:#}"))));
        }
        for index in item.indexes.iter().filter(|index| index.action == Action::UpdateMetadata) {
            let store = &self.stores[index.index];
            let updated = async {
                store.delete_stale(attachment_key, &index.fingerprint).await?;
                refresh_parent(store, attachment_key, &parent_item, &links).await?;
                anyhow::Ok(0)
            };
            results.push((index.index, index.action, updated.await.map_err(|error| format!("{error:#}"))));
        }
        Ok(Written {
            indexes: results,
            enrichment,
        })
    }

    /// Writes one index's planned document points and removes stale and unqualified ones; returns
    /// the number written.
    async fn write_documents(&self, plan: &DocumentPlan, store: &QdrantStore) -> anyhow::Result<usize> {
        let config = &self.settings.indexes[plan.index];
        let points = self.composer.document_points(config, &plan.write).await?;
        let written = points.len();
        if !points.is_empty() {
            store.upsert(points).await?;
        }
        let current: Vec<(String, String)> = plan
            .write
            .iter()
            .map(|target| (target.key.clone(), target.fingerprint.clone()))
            .chain(plan.stale.iter().cloned())
            .collect();
        store.delete_stale_documents(&current).await?;
        if !plan.unqualified.is_empty() {
            store.delete_documents(&plan.unqualified).await?;
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::chunker::chunk_document;

    fn indexed(fingerprints: &[&str], hashes: &[&str]) -> IndexedAttachment {
        IndexedAttachment {
            fingerprints: fingerprints.iter().map(|value| (*value).to_owned()).collect(),
            parent_hashes: hashes.iter().map(|value| (*value).to_owned()).collect(),
            title: None,
            parent: None,
            spaces: BTreeSet::new(),
        }
    }

    #[test]
    fn classify_covers_the_convergence_scenarios() {
        assert_eq!(classify("fp", "h1", None), Action::Index, "nothing indexed yet");
        assert_eq!(classify("fp", "h1", Some(&indexed(&["old"], &["h1"]))), Action::Reindex, "fingerprint differs");
        assert_eq!(classify("fp", "h1", Some(&indexed(&["fp"], &["h1"]))), Action::Unchanged);
        assert_eq!(classify("fp", "h2", Some(&indexed(&["fp"], &["h1"]))), Action::UpdateMetadata, "parent edited");
        assert_eq!(classify("fp", "h1", Some(&indexed(&["fp"], &[""]))), Action::UpdateMetadata, "hash missing");
        assert_eq!(
            classify("fp", "h1", Some(&indexed(&["fp", "old"], &["h1"]))),
            Action::UpdateMetadata,
            "interrupted after upsert: only the stale points are removed"
        );
        assert_eq!(
            classify("fp", "h1", Some(&indexed(&["fp"], &["h0", "h1"]))),
            Action::UpdateMetadata,
            "mixed hashes"
        );
    }

    fn state(count: usize) -> BTreeMap<String, IndexedAttachment> {
        (0..count).map(|index| (format!("K{index:03}"), indexed(&["fp"], &["h"]))).collect()
    }

    fn listed(range: std::ops::Range<usize>) -> BTreeSet<String> {
        range.map(|index| format!("K{index:03}")).collect()
    }

    fn deleted(deletion: Deletion) -> Vec<String> {
        match deletion {
            Deletion::Delete(keys) => keys,
            other => panic!("expected a deletion set, got {other:?}"),
        }
    }

    #[test]
    fn trashed_attachment_is_deleted() {
        let keys = deleted(plan_deletions(&listed(0..99), &state(100), true, false));
        assert_eq!(keys, vec!["K099"]);
    }

    #[test]
    fn nothing_is_deleted_when_nothing_is_absent_or_the_listing_is_empty() {
        assert!(deleted(plan_deletions(&listed(0..100), &state(100), true, false)).is_empty());
        assert!(deleted(plan_deletions(&BTreeSet::new(), &state(100), true, false)).is_empty());
        assert!(deleted(plan_deletions(&BTreeSet::new(), &state(100), true, true)).is_empty(), "even with force");
    }

    #[test]
    fn suspicious_listing_is_refused_unless_forced() {
        assert_eq!(plan_deletions(&listed(0..3), &state(200), true, false), Deletion::Refused(197));
        assert_eq!(deleted(plan_deletions(&listed(0..3), &state(200), true, true)).len(), 197);
    }

    #[test]
    fn guard_needs_both_more_than_ten_and_more_than_half() {
        // 10 of 12 absent: more than half but not more than 10.
        assert_eq!(deleted(plan_deletions(&listed(0..2), &state(12), true, false)).len(), 10);
        // 11 of 40 absent: more than 10 but not more than half.
        assert_eq!(deleted(plan_deletions(&listed(0..29), &state(40), true, false)).len(), 11);
        // 11 of 22 absent: exactly half is allowed.
        assert_eq!(deleted(plan_deletions(&listed(0..11), &state(22), true, false)).len(), 11);
        // 11 of 20 absent: more than 10 and more than half.
        assert_eq!(plan_deletions(&listed(0..9), &state(20), true, false), Deletion::Refused(11));
    }

    #[test]
    fn incomplete_listing_never_deletes() {
        assert_eq!(plan_deletions(&listed(0..50), &state(100), false, true), Deletion::IncompleteListing);
    }

    #[test]
    fn summary_exit_status_and_line() {
        let mut summary = Summary::default();
        for action in [Action::Index, Action::Index, Action::Unchanged] {
            summary.count(action);
        }
        assert!(!summary.is_failure());
        assert_eq!(
            summary.line(false),
            "index: summary: indexed=2 reindexed=0 updated-metadata=0 unchanged=1 deferred=0 skipped=0 documents=0 \
             deleted=0 failed=0 refused-deletions=0"
        );
        summary.failed = 1;
        assert!(summary.is_failure());
        assert!(
            Summary {
                refused_deletions: 5,
                ..Summary::default()
            }
            .is_failure()
        );
    }

    fn actions(counts: &[(Action, usize)]) -> Vec<Action> {
        counts.iter().flat_map(|(action, count)| std::iter::repeat_n(*action, *count)).collect()
    }

    #[test]
    fn coverage_of_a_partly_indexed_library() {
        let coverage =
            Coverage::count(actions(&[(Action::Unchanged, 40), (Action::Reindex, 3), (Action::Index, 7)]), 0, 0, None);
        assert_eq!(
            coverage,
            Coverage {
                pdf_attachments: 50,
                up_to_date: 40,
                reindex: 3,
                update_metadata: 0,
                not_indexed: 7,
                skipped: 0,
                failed: 0,
                no_longer_in_library: None,
                up_to_date_percent: Some(80.0),
                documents: None,
            }
        );
    }

    #[test]
    fn coverage_excludes_skips_and_counts_absent_attachments() {
        let deletion = Deletion::Delete(vec!["GONE0001".into(), "GONE0002".into()]);
        let coverage =
            Coverage::count(actions(&[(Action::Unchanged, 1), (Action::UpdateMetadata, 3)]), 2, 1, Some(&deletion));
        assert_eq!(coverage.pdf_attachments, 4, "skipped attachments are not in the share");
        assert_eq!(coverage.skipped, 2);
        assert_eq!(coverage.failed, 1);
        assert_eq!(coverage.update_metadata, 3);
        assert_eq!(coverage.no_longer_in_library, Some(2));
        assert_eq!(coverage.up_to_date_percent, Some(25.0));

        let refused = Coverage::count([], 0, 0, Some(&Deletion::Refused(12)));
        assert_eq!(refused.no_longer_in_library, Some(12));
        assert_eq!(refused.up_to_date_percent, None, "no PDF attachments, no share");
        let incomplete = Coverage::count([Action::Index], 0, 1, Some(&Deletion::IncompleteListing));
        assert_eq!(incomplete.no_longer_in_library, None, "an incomplete listing proves nothing");
        assert_eq!(incomplete.up_to_date_percent, Some(0.0), "an absent collection indexes nothing");
    }

    #[test]
    fn plan_rows_say_why_an_attachment_is_reindexed() {
        let action = |action, parent_changed, space_changed| IndexAction {
            index: 0,
            fingerprint: String::new(),
            action,
            cache_only: false,
            parent_changed,
            space_changed,
        };
        assert_eq!(action(Action::Reindex, false, true).reason(), "embedding changed");
        assert_eq!(action(Action::Reindex, true, false).reason(), "content or settings changed");
        assert_eq!(action(Action::UpdateMetadata, true, false).reason(), "metadata changed");
        assert_eq!(action(Action::UpdateMetadata, false, false).reason(), "stale points");
        assert_eq!(action(Action::Index, false, false).reason(), "");
    }

    #[test]
    fn outcome_lines_are_single_line_and_name_each_index() {
        let ok = Outcome {
            title: "A\nTitle".into(),
            attachment_key: "ABCD2345".into(),
            indexes: vec![IndexOutcome {
                index: "main".into(),
                action: Action::Index,
                result: Ok(12),
            }],
            enrichment: None,
            elapsed: Duration::from_millis(1500),
        };
        assert_eq!(ok.row().to_string(), "+ index           main         A Title [ABCD2345] 12 points (1.5s)");
        let mixed = Outcome {
            indexes: vec![
                IndexOutcome {
                    index: "main".into(),
                    action: Action::Reindex,
                    result: Ok(12),
                },
                IndexOutcome {
                    index: "small".into(),
                    action: Action::UpdateMetadata,
                    result: Err("boom\nbad".into()),
                },
            ],
            enrichment: Some(EnrichStats {
                requests: 3,
                cache_hits: 9,
            }),
            ..ok
        };
        assert_eq!(
            mixed.row().to_string(),
            "! update          main,small   A Title [ABCD2345] main: reindex 12 points; small: update-metadata \
             FAILED: boom bad (enrichment: 3 requests, 9 cached) (1.5s)"
        );
        let new_and_changed = Outcome {
            indexes: vec![
                IndexOutcome {
                    index: "main".into(),
                    action: Action::Index,
                    result: Ok(12),
                },
                IndexOutcome {
                    index: "small".into(),
                    action: Action::Reindex,
                    result: Ok(3),
                },
            ],
            ..mixed
        };
        assert_eq!(new_and_changed.row().change, Change::Modify, "a new index next to a changed one");
    }

    #[test]
    fn summary_counts_successes_by_action_and_failures_once() {
        let mut summary = Summary::default();
        summary.record(Action::Index, true);
        summary.record(Action::Reindex, false);
        summary.record(Action::UpdateMetadata, true);
        summary.record(Action::Index, false);
        assert_eq!(
            summary,
            Summary {
                indexed: 1,
                metadata_updated: 1,
                failed: 2,
                ..Summary::default()
            }
        );
    }

    #[test]
    fn removals_are_listed_with_their_title_and_reason() {
        #[derive(Default)]
        struct Rows(std::sync::Mutex<Vec<String>>);
        impl Progress for Rows {
            fn row(&self, row: &Row) {
                self.0.lock().expect("lock").push(row.to_string());
            }
        }
        let rows = Rows::default();
        let indexed = BTreeMap::from([(
            "TRASHED1".to_owned(),
            IndexedAttachment {
                title: Some("A Paper".to_owned()),
                ..indexed(&["fp"], &["h"])
            },
        )]);
        let withdrawn =
            BTreeMap::from([("TRASHED1".to_owned(), Withdrawn::Trashed), ("EXCLUDED".to_owned(), Withdrawn::Excluded)]);
        let keys = ["TRASHED1".to_owned(), "EXCLUDED".to_owned(), "UNTITLED".to_owned()];
        removal_rows(&rows, "main", &keys, &indexed, unqualified_reason(&withdrawn));
        let rows = rows.0.into_inner().expect("lock");
        assert!(rows[0].ends_with("main         A Paper [TRASHED1] document, in trash"), "{rows:?}");
        assert!(rows[1].ends_with("main         (untitled) [EXCLUDED] document, excluded"), "{rows:?}");
        assert!(rows[2].ends_with("main         (untitled) [UNTITLED] document, no longer qualifies"), "{rows:?}");
        assert!(rows.iter().all(|row| row.starts_with('-')), "{rows:?}");
    }

    #[test]
    fn only_titled_regular_items_get_document_points() {
        use serde_json::json;
        assert!(documentable(&json!({"itemType": "journalArticle", "title": "A Paper"})));
        assert!(!documentable(&json!({"itemType": "journalArticle", "title": "  "})));
        assert!(!documentable(&json!({"itemType": "journalArticle"})));
        assert!(!documentable(&json!({"itemType": "note", "title": "A note"})));
        assert!(!documentable(&json!({"itemType": "attachment", "title": "PDF"})));
    }

    /// A collection holding `attachments` (titled `T{n}`, two attachments per title) and
    /// `documents` items `K000…`.
    fn collection(attachments: usize, documents: usize) -> IndexedState {
        let titled = |count: usize| -> BTreeMap<String, IndexedAttachment> {
            state(count)
                .into_iter()
                .enumerate()
                .map(|(position, (key, entry))| {
                    let title = Some(format!("T{}", position / 2));
                    (
                        key,
                        IndexedAttachment {
                            title,
                            ..entry
                        },
                    )
                })
                .collect()
        };
        IndexedState {
            attachments: titled(attachments),
            documents: titled(documents),
        }
    }

    fn selection(attachments: std::ops::Range<usize>, items: std::ops::Range<usize>, all: bool) -> Selection {
        Selection {
            attachments: listed(attachments),
            items: listed(items),
            complete: true,
            all,
        }
    }

    fn differs() -> Vec<String> {
        vec!["dense vector `body` is missing".to_owned()]
    }

    /// The removed set and refusal of a recreation.
    fn recreated(rebuild: Rebuild) -> (Removed, bool) {
        match rebuild {
            Rebuild::Recreate {
                removed,
                refused,
                ..
            } => (removed, refused),
            other => panic!("expected a recreation, got {other:?}"),
        }
    }

    #[test]
    fn a_missing_collection_is_created_and_a_matching_one_rebuilt_in_place() {
        let state = collection(4, 2);
        let one = selection(1..2, 0..1, false);
        assert_eq!(plan_rebuild(false, differs(), &IndexedState::default(), &one, false), Rebuild::Create);
        let rebuild = plan_rebuild(true, Vec::new(), &state, &one, false);
        assert_eq!(rebuild, Rebuild::InPlace);
        let planned = rebuild.state(state.clone(), &one);
        assert!(planned.attachments["K001"].fingerprints.is_empty(), "the selection is written again");
        assert!(planned.documents["K000"].fingerprints.is_empty());
        for key in ["K000", "K002", "K003"] {
            assert_eq!(planned.attachments[key], state.attachments[key], "{key} outside the selection is kept");
        }
        assert_eq!(planned.documents["K001"], state.documents["K001"]);
        assert_eq!(
            classify("fp", "h", planned.attachments.get("K001")),
            Action::Reindex,
            "an indexed selected attachment is re-indexed"
        );
        assert_eq!(classify("fp", "h", planned.attachments.get("K000")), Action::Unchanged);
    }

    #[test]
    fn a_scoped_recreation_removes_everything_outside_and_needs_force() {
        let state = collection(12, 3);
        let (removed, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..2, 0..1, false), false));
        assert!(refused);
        assert_eq!((removed.attachments, removed.items), (10, 2));
        assert_eq!(removed.titles, ["T1", "T2", "T3", "T4", "T5"], "the first distinct titles, at most five");
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..2, 0..1, false), true));
        assert!(!refused, "--force allows the removal");
        let (removed, refused) =
            recreated(plan_rebuild(true, differs(), &state, &selection(0..12, 0..3, false), false));
        assert_eq!(removed, Removed::default());
        assert!(!refused, "nothing outside the selection: nothing to refuse");
        let planned = plan_rebuild(true, differs(), &state, &selection(0..2, 0..1, false), true)
            .state(state, &selection(0..2, 0..1, false));
        assert_eq!(planned, IndexedState::default(), "a recreated collection starts empty");
    }

    #[test]
    fn a_recreation_of_the_library_applies_the_deletion_guard() {
        let state = collection(40, 40);
        let (removed, refused) =
            recreated(plan_rebuild(true, differs(), &state, &selection(0..38, 0..39, true), false));
        assert_eq!((removed.attachments, removed.items), (2, 1));
        assert!(!refused, "a few attachments no longer in the library go without --force");
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..3, 0..40, true), false));
        assert!(refused, "more than half and more than ten attachments");
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..40, 0..3, true), false));
        assert!(refused, "the guard applies to items too");
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..0, 0..0, true), false));
        assert!(refused, "an empty listing removes everything, unlike a sync");
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &selection(0..3, 0..40, true), true));
        assert!(!refused);

        let incomplete = Selection {
            complete: false,
            ..selection(0..39, 0..40, true)
        };
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &incomplete, false));
        assert!(refused, "an incomplete listing proves nothing about the attachment it misses");
        let complete_items = Selection {
            complete: false,
            ..selection(0..40, 0..39, true)
        };
        let (_, refused) = recreated(plan_rebuild(true, differs(), &state, &complete_items, false));
        assert!(!refused, "the item listing is complete");
    }

    #[test]
    fn a_recreation_counts_its_removal_as_deleted_or_refused() {
        let recreate = |refused: bool| Rebuild::Recreate {
            differences: differs(),
            removed: Removed {
                attachments: 3,
                items: 2,
                titles: Vec::new(),
            },
            refused,
        };
        let mut summary = Summary::default();
        summary.recreation(&recreate(false));
        summary.recreation(&Rebuild::InPlace);
        assert_eq!((summary.deleted, summary.refused_deletions), (5, 0));
        summary.recreation(&recreate(true));
        assert_eq!((summary.deleted, summary.refused_deletions), (5, 5));
        assert!(summary.is_failure());
        assert!(recreate(true).is_refused() && !recreate(false).is_refused());
        assert!(
            Rebuild::Recreate {
                differences: differs(),
                removed: Removed::default(),
                refused: false,
            }
            .warning("main", true)
            .is_none()
        );
        assert!(recreate(false).warning("main", false).is_some());
    }

    mod embedding {
        use std::sync::Mutex;

        use httpmock::prelude::*;
        use serde_json::json;

        use super::*;
        use crate::semantic::embedding::EmbeddingConfig;
        use crate::semantic::mineru::{MineruOcrMode, MineruTier, ParseTimeout};
        use crate::semantic::profiles::{Bm25Config, Composition, ContextPart};
        use crate::semantic::progress::NoProgress;
        use crate::zotero::indexing_source::LibraryType;

        const STRUCTURED: &[u8] = include_bytes!("mineru/fixtures/structured_content.json");

        /// Records the lane events of a run.
        #[derive(Default)]
        struct Recorder(Mutex<Vec<(Lane, &'static str, u64)>>);

        impl Progress for Recorder {
            fn queued(&self, _id: TargetId, lane: Lane, units: u64) {
                self.0.lock().expect("lock").push((lane, "queued", units));
            }

            fn advance(&self, _id: TargetId, lane: Lane, units: u64) {
                self.0.lock().expect("lock").push((lane, "advance", units));
            }

            fn reused(&self, _id: TargetId, lane: Lane, units: u64) {
                self.0.lock().expect("lock").push((lane, "reused", units));
            }
        }

        struct Fixture {
            profiles: Profiles,
            indexes: Vec<IndexConfig>,
            mineru: MineruConfig,
            embedders: BTreeMap<String, EmbeddingClient>,
            cache: EmbeddingCache,
            tags: crate::semantic::tags::TagsConfig,
            _dir: tempfile::TempDir,
        }

        fn chunk_vector(name: &str, kind: VectorKind, context: &[ContextPart]) -> VectorConfig {
            VectorConfig {
                name: name.into(),
                kind,
                composition: Composition::Chunk {
                    blocks: None,
                    context: context.to_vec(),
                },
            }
        }

        impl Fixture {
            /// Two indexes with the default chunking: `a` (dense `body` and bm25 `keywords`) and
            /// `b` (`body` only).
            fn new(server: &MockServer) -> Self {
                let endpoint = EmbeddingConfig {
                    dimensions: 2,
                    batch_size: 1,
                    ..EmbeddingConfig::for_test(&server.url("/v1/"), "m")
                };
                let dense = VectorKind::Dense {
                    embedding: "e".into(),
                };
                let profiles = Profiles {
                    embeddings: BTreeMap::from([("e".to_owned(), endpoint.clone())]),
                    vectors: BTreeMap::from([
                        ("body".to_owned(), chunk_vector("body", dense, &[ContextPart::Title])),
                        ("keywords".to_owned(), chunk_vector("keywords", VectorKind::Bm25(Bm25Config::default()), &[])),
                    ]),
                    ..Profiles::default()
                };
                let index = |name: &str, vectors: &[&str]| IndexConfig {
                    name: name.into(),
                    collection: format!("c_{name}"),
                    vectors: vectors.iter().map(|vector| (*vector).to_owned()).collect(),
                    chunking: ChunkingConfig::default(),
                };
                let dir = tempfile::tempdir().expect("tempdir");
                Self {
                    indexes: vec![index("a", &["body", "keywords"]), index("b", &["body"])],
                    profiles,
                    mineru: MineruConfig {
                        url: "http://127.0.0.1:8000".parse().expect("url"),
                        api_key_env: None,
                        tier: MineruTier::Standard,
                        ocr_mode: MineruOcrMode::Txt,
                        parse_timeout: ParseTimeout {
                            per_page: Duration::from_secs(1),
                            minimum: Duration::from_secs(1),
                        },
                        poll_interval: Duration::from_millis(1),
                        concurrency: 2,
                    },
                    embedders: BTreeMap::from([(
                        "e".to_owned(),
                        EmbeddingClient::new(&endpoint, None).expect("client"),
                    )]),
                    cache: EmbeddingCache::new(dir.path()),
                    tags: Default::default(),
                    _dir: dir,
                }
            }

            fn settings(&self) -> Settings<'_> {
                Settings {
                    library: LibraryIdentity::new(LibraryType::Users, 0),
                    mineru: &self.mineru,
                    enrichment: None,
                    profiles: &self.profiles,
                    indexes: &self.indexes,
                    tags: &self.tags,
                }
            }

            /// The texts the fixture's chunks are embedded as by `body`, in order.
            fn texts(&self) -> Vec<String> {
                let parsed = document::parse(STRUCTURED).expect("fixture parses");
                let body = &self.profiles.vectors["body"];
                chunk_document(&parsed, &ChunkingConfig::default())
                    .iter()
                    .filter_map(|chunk| body.chunk_text("A Paper", "", chunk))
                    .collect()
            }
        }

        /// Chunks and embeds the fixture for both indexes; returns each index's points and what the
        /// requests spent.
        async fn embed(fixture: &Fixture, progress: &dyn Progress) -> (Vec<anyhow::Result<Vec<Point>>>, Ledger) {
            embed_document(fixture, STRUCTURED, progress, false).await
        }

        /// Chunks and embeds a document for every index of the fixture.
        async fn embed_document(
            fixture: &Fixture,
            structured: &[u8],
            progress: &dyn Progress,
            cache_only: bool,
        ) -> (Vec<anyhow::Result<Vec<Point>>>, Ledger) {
            let settings = fixture.settings();
            let parent_item = json!({"key": "PARENT01", "version": 1, "title": "A Paper"});
            let links = AttachmentLinks::new(settings.library, "PARENT01", "ABCD2345");
            let target = TargetContext {
                attachment_key: "ABCD2345",
                title: "A Paper",
                parent_item: &parent_item,
                attachment: json!({"key": "ABCD2345"}),
                links: &links,
            };
            let actions: Vec<IndexAction> = (0..fixture.indexes.len())
                .map(|index| IndexAction {
                    index,
                    fingerprint: format!("fp{index}"),
                    action: Action::Index,
                    cache_only,
                    parent_changed: false,
                    space_changed: false,
                })
                .collect();
            let indexes: Vec<&IndexAction> = actions.iter().collect();
            let composer = Composer {
                settings: &settings,
                vectors: Vectors {
                    settings: &settings,
                    embedders: &fixture.embedders,
                    cache: &fixture.cache,
                },
                enricher: None,
                progress,
                spent: Mutex::default(),
            };
            let (results, enrichment) = composer
                .embed(0, structured.to_vec(), &BTreeMap::new(), &target, &indexes)
                .await
                .expect("chunking succeeds");
            assert!(enrichment.is_none());
            let spent = composer.spent.into_inner().expect("lock");
            (results.into_iter().map(|(_, points)| points).collect(), spent)
        }

        #[test]
        fn items_take_their_state_per_index_from_the_plan_and_the_run() {
            use crate::semantic::tags::State;
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let settings = fixture.settings();
            let mut cached = TargetRow::new("PARENT01".into(), "ATTACH01".into());
            cached.status = TargetStatus::Cached;
            let mut unavailable = TargetRow::new("PARENT02".into(), "ATTACH02".into());
            unavailable.status = TargetStatus::Unavailable("file_missing");
            let plan = ExtractPlan {
                rows: vec![cached, unavailable],
                parents: Vec::new(),
                withdrawn: BTreeMap::new(),
                excluded: Vec::new(),
            };
            let action = |index, action| IndexAction {
                index,
                fingerprint: String::new(),
                action,
                cache_only: false,
                parent_changed: false,
                space_changed: false,
            };
            let planned = [Planned {
                row: &plan.rows[0],
                indexes: vec![action(0, Action::Unchanged), action(1, Action::Index)],
            }];
            let states =
                |outcomes: &Outcomes| item_states(&plan, &planned, &[], &[], &settings, outcomes, &BTreeMap::new());
            let before = states(&Outcomes::new());
            assert_eq!(
                before.of("PARENT01"),
                Some(&BTreeMap::from([("a".to_owned(), State::Indexed), ("b".to_owned(), State::NotIndexed)]))
            );
            assert_eq!(
                before.of("PARENT02"),
                Some(&BTreeMap::from([("a".to_owned(), State::Failed), ("b".to_owned(), State::Failed)])),
                "a PDF that cannot be read fails in every chunked index"
            );
            let after = states(&Outcomes::from([(("ATTACH01".to_owned(), 1), false)]));
            assert_eq!(after.of("PARENT01").and_then(|states| states.get("b")), Some(&State::Failed));
        }

        #[test]
        fn trashed_items_and_their_children_are_removed_by_a_scoped_sync() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let child = |parent: &str| IndexedAttachment {
                parent: Some(parent.to_owned()),
                ..indexed(&["fp"], &["h"])
            };
            let state = IndexedState {
                attachments: BTreeMap::from([
                    ("TRASHED1".to_owned(), child("PARENT01")),
                    ("CHILD001".to_owned(), child("TRASHED2")),
                    ("KEPT0001".to_owned(), child("PARENT01")),
                ]),
                documents: BTreeMap::new(),
            };
            let plan = ExtractPlan {
                rows: Vec::new(),
                parents: Vec::new(),
                withdrawn: BTreeMap::from([
                    ("TRASHED1".to_owned(), Withdrawn::Trashed),
                    ("TRASHED2".to_owned(), Withdrawn::Excluded),
                ]),
                excluded: Vec::new(),
            };
            let classification =
                classify_targets(&plan, &[state.clone(), state], &fixture.settings(), false, false, false);
            assert_eq!(
                classification.withdrawn[0],
                ["CHILD001", "TRASHED1"],
                "the trashed attachment, and the child of an excluded parent"
            );
            assert!(classification.deletions[0].is_none(), "a scoped sync deletes nothing else");
            assert_eq!(classification.coverage(0).no_longer_in_library, Some(2));
        }

        #[tokio::test]
        async fn element_points_sit_next_to_the_chunks_they_come_from() {
            const STANDARD: &[u8] = include_bytes!("mineru/fixtures/standard_structured_content.json");
            let server = MockServer::start();
            let mut fixture = Fixture::new(&server);
            let bm25 = |name: &str, composition: Composition| {
                let vector = VectorConfig {
                    name: name.into(),
                    kind: VectorKind::Bm25(Bm25Config::default()),
                    composition,
                };
                (name.to_owned(), vector)
            };
            let element = |level: Level| Composition::Element {
                level,
                parts: vec![crate::semantic::profiles::ElementPart::Content],
                context: vec![ContextPart::Headings],
            };
            fixture
                .profiles
                .vectors
                .extend([bm25("equations", element(Level::Equation)), bm25("figures", element(Level::Figure))]);
            fixture.indexes.truncate(1);
            fixture.indexes[0].vectors = ["keywords", "equations", "figures"].map(str::to_owned).to_vec();
            let (results, spent) = embed_document(&fixture, STANDARD, &NoProgress, false).await;
            assert!(spent.entries.is_empty(), "BM25 only");
            let points = results.into_iter().next().expect("one index").expect("points");
            let level = |point: &Point| point.payload["index"]["level"].as_str().unwrap_or_default().to_owned();
            let count = |wanted: &str| points.iter().filter(|point| level(point) == wanted).count();
            assert_eq!((count("equation"), count("figure")), (11, 2), "two adjoining equations are one run");
            let chunks = chunk_document(&document::parse(STANDARD).expect("parses"), &ChunkingConfig::default());
            assert_eq!(count("chunk"), chunks.len());
            let by_id: BTreeMap<&str, &Point> = points.iter().map(|point| (point.id.as_str(), point)).collect();
            for point in points.iter().filter(|point| level(point) == "chunk") {
                assert_eq!(point.payload["index"]["chunk_id"].as_str(), Some(point.id.as_str()), "its own ID");
            }
            for point in points.iter().filter(|point| level(point) == "equation") {
                let element = &point.payload["element"];
                let chunk_id = point.payload["index"]["chunk_id"].as_str().expect("a chunk ID");
                let holder = by_id.get(chunk_id).map(|chunk| &chunk.payload["chunk"]["text"]);
                let first = element["content"].as_str().and_then(|latex| latex.lines().next()).expect("content");
                assert!(
                    holder.and_then(Value::as_str).is_some_and(|text| text.contains(first)),
                    "the chunk point holds {first}"
                );
                assert_eq!(point.vectors.keys().collect::<Vec<_>>(), ["equations"], "only its level's vectors");
            }
            let ids: BTreeSet<&str> = points.iter().map(|point| point.id.as_str()).collect();
            assert_eq!(ids.len(), points.len(), "point IDs are distinct across levels");
        }

        #[test]
        fn an_image_over_the_endpoints_limit_gets_no_image_vector() {
            #[derive(Default)]
            struct Notes(Mutex<Vec<String>>);
            impl Progress for Notes {
                fn log(&self, _level: LogLevel, message: &str) {
                    self.0.lock().expect("lock").push(message.to_owned());
                }
            }
            let server = MockServer::start();
            let mut fixture = Fixture::new(&server);
            let endpoint = fixture.profiles.embeddings.get_mut("e").expect("endpoint");
            (endpoint.max_image_pixels, endpoint.max_image_bytes) = (Some(100), Some(64));
            let vector = VectorConfig {
                name: "figure-images".into(),
                kind: VectorKind::Dense {
                    embedding: "e".into(),
                },
                composition: Composition::Image {
                    level: Level::Figure,
                },
            };
            let png = |width: u32, height: u32| {
                let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
                bytes.extend(width.to_be_bytes());
                bytes.extend(height.to_be_bytes());
                bytes
            };
            let images = BTreeMap::from([
                ("images/small.png".to_owned(), png(10, 10)),
                ("images/big.png".to_owned(), png(20, 10)),
                ("images/heavy.png".to_owned(), [png(2, 2), vec![0; 100]].concat()),
            ]);
            let parsed = document::parse(STRUCTURED).expect("fixture parses");
            let chunks = chunk_document(&parsed, &ChunkingConfig::default());
            let figure = |image: &str| Element {
                kind: crate::semantic::mineru::references::RefKind::Figure,
                labels: vec!["3".into()],
                image: Some(image.into()),
                ..chunks.iter().flat_map(|chunk| &chunk.elements).next().expect("an element").clone()
            };
            let settings = fixture.settings();
            let notes = Notes::default();
            let composer = Composer {
                settings: &settings,
                vectors: Vectors {
                    settings: &settings,
                    embedders: &fixture.embedders,
                    cache: &fixture.cache,
                },
                enricher: None,
                progress: &notes,
                spent: Mutex::default(),
            };
            let parent_item = json!({"key": "PARENT01"});
            let links = AttachmentLinks::new(settings.library, "PARENT01", "ABCD2345");
            let target = TargetContext {
                attachment_key: "ABCD2345",
                title: "A Paper",
                parent_item: &parent_item,
                attachment: json!({"key": "ABCD2345"}),
                links: &links,
            };
            assert!(composer.image_input(&vector, &figure("images/small.png"), &images, &target).is_some());
            assert!(composer.image_input(&vector, &figure("images/big.png"), &images, &target).is_none());
            assert!(composer.image_input(&vector, &figure("images/heavy.png"), &images, &target).is_none());
            let notes = notes.0.into_inner().expect("lock");
            assert_eq!(notes.len(), 2, "{notes:?}");
            assert!(notes.iter().all(|note| note.contains("[ABCD2345] figure 3")), "{notes:?}");
        }

        #[tokio::test]
        async fn a_documents_embedding_total_is_queued_before_its_first_request() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [0.5, 0.5]}]}));
            });
            let recorder = Recorder::default();
            embed(&fixture, &recorder).await;
            let events: Vec<(&str, u64)> = recorder
                .0
                .into_inner()
                .expect("lock")
                .into_iter()
                .filter(|(lane, ..)| *lane == Lane::Embed)
                .map(|(_, event, units)| (event, units))
                .collect();
            let first_work = events.iter().position(|(event, _)| *event != "queued").expect("embedded");
            let queued: u64 = events.iter().filter(|(event, _)| *event == "queued").map(|(_, units)| units).sum();
            let queued_first: u64 = events[..first_work].iter().map(|(_, units)| units).sum();
            // `body` in both indexes, one endpoint: one queue event with every chunk of both.
            assert_eq!(queued_first, 2 * fixture.texts().len() as u64);
            assert_eq!(queued, queued_first, "nothing is queued once embedding started");
        }

        #[test]
        fn the_space_follows_the_embedding_model_but_not_its_host() {
            let server = MockServer::start();
            let mut fixture = Fixture::new(&server);
            let space = |fixture: &Fixture| fixture.settings().space(&fixture.indexes[0]);
            let original = space(&fixture);
            let state = |spaces: &[&str]| IndexedState {
                attachments: BTreeMap::from([(
                    "ABCD2345".to_owned(),
                    IndexedAttachment {
                        spaces: spaces.iter().map(|space| (*space).to_owned()).collect(),
                        ..IndexedAttachment::default()
                    },
                )]),
                ..IndexedState::default()
            };
            assert!(!space_changed(&state(&[]), &original), "points from before index.space match");
            assert!(!space_changed(&state(&[&original]), &original));
            let endpoint = fixture.profiles.embeddings.get_mut("e").expect("endpoint");
            endpoint.base_url = "https://elsewhere.example/v1/".parse().expect("url");
            assert_eq!(space(&fixture), original, "another host serves the same model");
            let endpoint = fixture.profiles.embeddings.get_mut("e").expect("endpoint");
            endpoint.model = "other".into();
            let replaced = space(&fixture);
            assert!(space_changed(&state(&[&original]), &replaced), "another model");
        }

        #[tokio::test]
        async fn an_outdated_attachment_is_reindexed_only_from_the_cache() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let mock = server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [0.5, 0.5]}]}));
            });
            for result in embed_document(&fixture, STRUCTURED, &NoProgress, true).await.0 {
                let error = result.expect_err("nothing is cached");
                assert!(is_deferred(&error), "{error:#}");
            }
            mock.assert_calls(0);
            for result in embed(&fixture, &NoProgress).await.0 {
                result.expect("embeds");
            }
            let calls = mock.calls();
            for result in embed_document(&fixture, STRUCTURED, &NoProgress, true).await.0 {
                result.expect("from the cache");
            }
            mock.assert_calls(calls);
        }

        #[tokio::test]
        async fn a_failed_batch_fails_the_index_without_points() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let texts = fixture.texts();
            assert!(texts.len() > 2, "the fixture has several chunks");
            let first = server.mock(|when, then| {
                when.method(POST)
                    .path("/v1/embeddings")
                    .json_body(json!({"model": "m", "input": [texts[0]], "dimensions": 2}));
                then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [1.0, 0.0]}]}));
            });
            // Every later batch is rejected: the indexes must fail as a whole.
            let rest = server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(400).body("rejected");
            });
            for result in embed(&fixture, &NoProgress).await.0 {
                let Err(error) = result else {
                    panic!("a failed batch fails the index");
                };
                assert!(format!("{error:#}").contains("rejected"), "{error:#}");
            }
            assert!(first.calls() >= 1);
            assert!(rest.calls() >= 1);
        }

        #[tokio::test]
        async fn indexes_share_chunks_and_a_rerun_is_answered_by_the_cache() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let mock = server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [0.5, 0.5]}],
                    "usage": {"prompt_tokens": 7}}));
            });
            let recorder = Recorder::default();
            let (results, spent) = embed(&fixture, &recorder).await;
            let chunks = fixture.texts().len();
            let points: Vec<Vec<Point>> = results.into_iter().map(|result| result.expect("embeds")).collect();
            assert_eq!(points[0].len(), chunks);
            assert_eq!(points[1].len(), chunks);
            for point in points.iter().flatten() {
                assert_eq!(
                    point.payload["index"]["usage"],
                    json!({"vectors": {"body": {"tokens": 7}}}),
                    "every point records what its dense vector cost, also when it came from the cache"
                );
            }
            let body = |index: &str| Key {
                index: Some(index.into()),
                vector: Some("body".into()),
                kind: Kind::Embedding,
                endpoint: "e".into(),
                model: "m".into(),
                ..Key::default()
            };
            assert_eq!(spent.entries.len(), 1, "index b's vectors came from the cache: no spend");
            assert_eq!(spent.entries[&body("a")].priced.requests, chunks as u64);
            assert_eq!(spent.entries[&body("a")].priced.input_tokens, 7 * chunks as u64);
            for point in &points[0] {
                assert_eq!(point.vectors.keys().collect::<Vec<_>>(), ["body", "keywords"]);
                assert_eq!(point.vectors["body"], VectorValue::Dense(vec![0.5, 0.5]));
                assert!(matches!(&point.vectors["keywords"], VectorValue::Bm25 { text, .. } if !text.is_empty()));
            }
            let ids: BTreeSet<&str> = points.iter().flatten().map(|point| point.id.as_str()).collect();
            assert_eq!(ids.len(), 2 * chunks, "point IDs are distinct across indexes");
            mock.assert_calls(chunks);
            let events = recorder.0.into_inner().expect("lock");
            let sum = |kind: &str| -> u64 {
                events.iter().filter(|(_, event, _)| *event == kind).map(|(_, _, units)| units).sum()
            };
            assert_eq!(sum("advance"), chunks as u64, "index a's texts are embedded");
            assert_eq!(sum("reused"), chunks as u64, "index b's identical texts come from the cache");
            assert_eq!(sum("queued"), 2 * chunks as u64, "every text is queued once per index");

            // A rebuild (or a new index with the same vector) re-embeds nothing, spends nothing and
            // records the cached usage.
            let (again, spent) = embed(&fixture, &NoProgress).await;
            assert!(spent.entries.is_empty());
            let again: Vec<Vec<Point>> = again.into_iter().map(|result| result.expect("cached")).collect();
            assert_eq!(again[0][0].payload["index"]["usage"], points[0][0].payload["index"]["usage"]);
            mock.assert_calls(chunks);
        }
    }
}
