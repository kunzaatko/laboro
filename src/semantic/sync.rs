//! `index sync`: converge the Qdrant collection to the Zotero library.
//!
//! Per target, [`classify`] compares the attachment's fingerprint with what the
//! collection stores; only changed targets are extracted, chunked, embedded and
//! upserted, then their stale points are deleted. Every write is idempotent
//! (deterministic point IDs), so a rerun after any interruption converges.
//! [`plan_deletions`] decides which indexed attachments an unscoped sync removes.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use tokio_util::sync::CancellationToken;

use crate::semantic::embedding::{EmbeddingClient, EmbeddingConfig};
use crate::semantic::enrich::{EnrichStats, Enricher, EnrichmentConfig};
use crate::semantic::extract::{
    ExtractService, ITEM_NOT_FOUND, Prepared, SelectorUnion, TargetRow, TargetStatus, no_chunks,
};
use crate::semantic::index::{self, FingerprintInputs, IndexStamp};
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::{CHUNKER_VERSION, ChunkingConfig, chunk_document};
use crate::semantic::mineru::document;
use crate::semantic::payload::{attachment_payload, parent_item_payload};
use crate::semantic::qdrant::{IndexedAttachment, KeywordConfig, Point, QdrantStore};
use crate::text::safe_text;
use crate::zotero::indexing::IndexingSource;
use crate::zotero::indexing_source::LibraryIdentity;

/// A deletion set larger than this and larger than half of the indexed attachments needs `--force`.
const DELETION_GUARD_MIN: usize = 10;

/// What sync does for one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Nothing is indexed for the attachment yet.
    Index,
    /// The attachment's fingerprint changed: re-embed and replace its points.
    Reindex,
    /// Same content: remove leftover stale points and refresh the parent metadata.
    UpdateMetadata,
    Unchanged,
    /// Not indexable: not a PDF, or its file is unavailable.
    Skip,
}

impl Action {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Reindex => "reindex",
            Self::UpdateMetadata => "update-metadata",
            Self::Unchanged => "unchanged",
            Self::Skip => "skip",
        }
    }

    fn needs_embedding(self) -> bool {
        matches!(self, Self::Index | Self::Reindex)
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

/// Indexed attachments absent from the library listing. An empty listing deletes nothing and a
/// large deletion set needs `force`.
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
    if !force && absent.len() > DELETION_GUARD_MIN && absent.len() * 2 > indexed.len() {
        return Deletion::Refused(absent.len());
    }
    Deletion::Delete(absent)
}

/// Fixed inputs of one sync run.
pub(crate) struct Settings<'a> {
    pub(crate) library: LibraryIdentity,
    pub(crate) embedding: &'a EmbeddingConfig,
    pub(crate) mineru: &'a MineruConfig,
    pub(crate) chunking: &'a ChunkingConfig,
    /// `None` while `[enrichment]` is absent.
    pub(crate) enrichment: Option<&'a EnrichmentConfig>,
    /// BM25 settings of the `chunk.text` index.
    pub(crate) keyword: &'a KeywordConfig,
}

pub(crate) enum Mode<'a> {
    /// Reads Zotero, the cache and the collection only.
    DryRun,
    Write {
        embedder: &'a EmbeddingClient,
        /// Present when `[enrichment]` is configured.
        enricher: Option<&'a Enricher>,
        force: bool,
        /// Drop and recreate the collection first.
        rebuild: bool,
    },
}

/// One processed target, reported as it finishes.
#[derive(Debug)]
pub(crate) struct Outcome {
    pub(crate) action: Action,
    pub(crate) title: String,
    pub(crate) attachment_key: String,
    /// Chunk count (re-indexed targets) or the error text.
    pub(crate) result: Result<usize, String>,
    /// Enrichment requests and cache hits of a re-indexed target, when enrichment ran.
    pub(crate) enrichment: Option<EnrichStats>,
    pub(crate) elapsed: Duration,
}

impl Outcome {
    /// One progress line: no secrets and no local paths.
    pub(crate) fn line(&self) -> String {
        let detail = match (&self.result, self.action.needs_embedding()) {
            (Ok(chunks), true) => match self.enrichment {
                Some(stats) => {
                    format!("{chunks} chunks (enrichment: {} requests, {} cached)", stats.requests, stats.cache_hits)
                }
                None => format!("{chunks} chunks"),
            },
            (Ok(_), false) => "ok".to_owned(),
            (Err(error), _) => format!("FAILED: {}", safe_text(error)),
        };
        format!(
            "index: {} {} [{}] {detail} ({:.1}s)",
            self.action.label(),
            safe_text(&self.title),
            self.attachment_key,
            self.elapsed.as_secs_f32()
        )
    }
}

/// Counts for the final summary line and the exit status.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) indexed: usize,
    pub(crate) reindexed: usize,
    pub(crate) metadata_updated: usize,
    pub(crate) unchanged: usize,
    pub(crate) skipped: usize,
    pub(crate) deleted: usize,
    pub(crate) failed: usize,
    pub(crate) refused_deletions: usize,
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
            "{prefix}: indexed={} reindexed={} updated-metadata={} unchanged={} skipped={} deleted={} failed={} \
             refused-deletions={}",
            self.indexed,
            self.reindexed,
            self.metadata_updated,
            self.unchanged,
            self.skipped,
            self.deleted,
            self.failed,
            self.refused_deletions
        )
    }

    fn count(&mut self, action: Action) {
        match action {
            Action::Index => self.indexed += 1,
            Action::Reindex => self.reindexed += 1,
            Action::UpdateMetadata => self.metadata_updated += 1,
            Action::Unchanged => self.unchanged += 1,
            Action::Skip => self.skipped += 1,
        }
    }
}

struct Planned<'a> {
    row: &'a TargetRow,
    fingerprint: String,
    action: Action,
}

/// Runs a sync (or its dry run) and reports each target through `progress`.
pub(crate) async fn run<S: IndexingSource>(
    service: &ExtractService<S>,
    store: &QdrantStore,
    settings: &Settings<'_>,
    selectors: &SelectorUnion,
    mode: Mode<'_>,
    mut progress: impl FnMut(&str),
) -> anyhow::Result<Summary> {
    let plan = service.plan(selectors).await.context("listing Zotero targets failed")?;

    let (dimension, state) = match &mode {
        Mode::DryRun => dry_run_state(store, settings.embedding).await?,
        Mode::Write {
            embedder,
            rebuild,
            ..
        } => {
            let dimension = embedder.resolve_dimension().await?;
            if *rebuild {
                store.recreate(dimension, settings.keyword).await?;
            } else {
                store.ensure_collection(dimension, settings.keyword).await?;
            }
            (Some(dimension), store.indexed_state().await?)
        }
    };

    let mut summary = Summary::default();
    let mut planned = Vec::new();
    for row in &plan.rows {
        let Some(prepared) = &row.prepared else {
            // Rows without a key come from failed listings or lookups; the rest are skipped.
            if row.attachment_key.is_empty() {
                summary.failed += 1;
                match (&row.selector, row.status) {
                    (Some(selector), TargetStatus::Unavailable(ITEM_NOT_FOUND)) => {
                        progress(&format!("index: no Zotero item matches '{}'", safe_text(selector)));
                    }
                    (Some(selector), _) => {
                        progress(&format!("index: FAILED looking up item '{}'", safe_text(selector)));
                    }
                    (None, _) => progress(&format!(
                        "index: FAILED listing parent {} (attachments could not be read)",
                        row.parent_key
                    )),
                }
            } else {
                summary.count(Action::Skip);
                progress(&format!("index: skip [{}] (not an indexable PDF or file unavailable)", row.attachment_key));
            }
            continue;
        };
        let fingerprint = fingerprint_for(prepared, settings, dimension.unwrap_or(0));
        let parent_item = parent_item_payload(&prepared.parent.data);
        let action = classify(&fingerprint, &index::parent_hash(&parent_item), state.get(&row.attachment_key));
        planned.push(Planned {
            row,
            fingerprint,
            action,
        });
    }

    let deletion = selectors.all.then(|| {
        let listed: BTreeSet<String> = plan
            .rows
            .iter()
            .filter(|row| !row.attachment_key.is_empty() && row.status != TargetStatus::Skipped)
            .map(|row| row.attachment_key.clone())
            .collect();
        let complete = plan.rows.iter().all(|row| !row.attachment_key.is_empty());
        let force = matches!(
            mode,
            Mode::Write {
                force: true,
                ..
            }
        );
        plan_deletions(&listed, &state, complete, force)
    });

    let Mode::Write {
        embedder,
        enricher,
        ..
    } = mode
    else {
        // Dry run: print the plan and the totals only.
        for item in &planned {
            progress(&format!(
                "{:<15} {} [{}]{}",
                item.action.label(),
                safe_text(item.row.parent_title.as_deref().unwrap_or("(untitled)")),
                item.row.attachment_key,
                if item.action.needs_embedding() && !item.row.is_cached() {
                    " (needs extraction)"
                } else {
                    ""
                },
            ));
            summary.count(item.action);
        }
        match deletion {
            Some(Deletion::Delete(keys)) => {
                for key in &keys {
                    progress(&format!("{:<15} [{key}]", "delete"));
                }
                summary.deleted = keys.len();
            }
            Some(Deletion::Refused(count)) => {
                progress(&format!("deletion of {count} attachments would be refused without --force"));
                summary.refused_deletions = count;
            }
            Some(Deletion::IncompleteListing) => progress("deletion skipped: the attachment listing is incomplete"),
            None => {}
        }
        return Ok(summary);
    };

    if planned.iter().any(|item| item.action.needs_embedding() && !item.row.is_cached()) {
        service.ensure_server().await?;
    }
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    for item in &planned {
        if item.action == Action::Unchanged {
            summary.count(item.action);
            continue;
        }
        let started = Instant::now();
        let result = if cancel.is_cancelled() {
            Err(anyhow::anyhow!("cancelled before this target"))
        } else {
            process(service, store, embedder, enricher, settings, item, &cancel).await
        };
        let (result, enrichment) = match result {
            Ok(written) => (Ok(written.chunks), written.enrichment),
            Err(error) => (Err(format!("{error:#}")), None),
        };
        let outcome = Outcome {
            action: item.action,
            title: item.row.parent_title.clone().unwrap_or_else(|| "(untitled)".to_owned()),
            attachment_key: item.row.attachment_key.clone(),
            result,
            enrichment,
            elapsed: started.elapsed(),
        };
        if outcome.result.is_err() {
            summary.failed += 1;
        } else {
            summary.count(item.action);
        }
        progress(&outcome.line());
    }
    listener.abort();

    match deletion {
        Some(Deletion::Delete(keys)) if !keys.is_empty() => {
            store.delete_attachments(&keys).await?;
            summary.deleted = keys.len();
        }
        Some(Deletion::Refused(count)) => {
            progress(&format!("index: refused to delete {count} attachments; rerun with --force if intended"));
            summary.refused_deletions = count;
        }
        Some(Deletion::IncompleteListing) => progress("index: deletion skipped: the attachment listing is incomplete"),
        _ => {}
    }
    Ok(summary)
}

/// Dry-run view of the collection: its dense size and indexed state, both empty when absent.
async fn dry_run_state(
    store: &QdrantStore,
    embedding: &EmbeddingConfig,
) -> anyhow::Result<(Option<usize>, BTreeMap<String, IndexedAttachment>)> {
    if !store.collection_exists().await? {
        return Ok((None, BTreeMap::new()));
    }
    let existing = store.dense_dimension().await?;
    let dimension = embedding.dimensions.map(|dimensions| dimensions as usize).or(existing.map(|size| size as usize));
    Ok((dimension, store.indexed_state().await?))
}

fn fingerprint_for(prepared: &Prepared, settings: &Settings<'_>, dimension: usize) -> String {
    let freshness = &prepared.metadata.freshness;
    let md5 = freshness.md5.map(hex::encode);
    index::fingerprint(&FingerprintInputs {
        attachment_key: &freshness.attachment_key,
        md5: md5.as_deref(),
        mtime: freshness.mtime_ms,
        tier: settings.mineru.tier.as_str(),
        ocr_mode: settings.mineru.ocr_mode.as_str(),
        chunker_version: CHUNKER_VERSION,
        chunking: settings.chunking,
        payload_version: index::PAYLOAD_VERSION,
        embedding_base_url: settings.embedding.base_url.as_str(),
        embedding_model: &settings.embedding.model,
        dimensions: dimension,
        document_prefix: &settings.embedding.document_prefix,
        embed_parts: &settings.embedding.embed_parts,
        enrichment: settings.enrichment.map(EnrichmentConfig::fingerprint_value),
    })
}

/// What one target's writes produced.
struct Written {
    chunks: usize,
    enrichment: Option<EnrichStats>,
}

impl Written {
    const NONE: Self = Self {
        chunks: 0,
        enrichment: None,
    };
}

/// Performs the action's writes for one target.
async fn process<S: IndexingSource>(
    service: &ExtractService<S>,
    store: &QdrantStore,
    embedder: &EmbeddingClient,
    enricher: Option<&Enricher>,
    settings: &Settings<'_>,
    item: &Planned<'_>,
    cancel: &CancellationToken,
) -> anyhow::Result<Written> {
    let attachment_key = item.row.attachment_key.as_str();
    let prepared = item.row.prepared.as_ref().context("target was not inspected")?;
    let parent_item = parent_item_payload(&prepared.parent.data);
    match item.action {
        Action::Index | Action::Reindex => {
            let structured = service.structured_content(item.row, cancel).await?;
            let parsed = document::parse(&structured)?;
            let mut chunks = chunk_document(&parsed, settings.chunking);
            if chunks.is_empty() {
                // Leaves the attachment's existing points untouched.
                return Err(no_chunks(settings.mineru).into());
            }
            let title = prepared.parent.title().unwrap_or_default();
            // A failed enrichment fails the attachment before anything is written.
            let enrichment = match enricher {
                Some(enricher) => Some(enricher.enrich(title, &mut chunks).await.context("enrichment failed")?),
                None => None,
            };
            let texts: Vec<String> = chunks
                .iter()
                .map(|chunk| {
                    index::document_text(
                        &settings.embedding.document_prefix,
                        title,
                        &settings.embedding.embed_parts,
                        chunk,
                    )
                })
                .collect();
            let vectors = embedder.embed(&texts).await?;
            let attachment = attachment_payload(&prepared.metadata.data);
            let indexed_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let stamp = IndexStamp {
                fingerprint: &item.fingerprint,
                chunker_version: CHUNKER_VERSION,
                embedding_model: &settings.embedding.model,
                indexed_at: &indexed_at,
            };
            let points: Vec<Point> = chunks
                .iter()
                .zip(vectors)
                .map(|(chunk, vector)| Point {
                    id: index::point_id(settings.library, attachment_key, &item.fingerprint, chunk.ordinal),
                    vector,
                    payload: index::compose_payload(
                        &parent_item,
                        &attachment,
                        chunk,
                        chunks.len(),
                        parsed.producer_version.as_deref(),
                        &stamp,
                    ),
                })
                .collect();
            if !points.is_empty() {
                store.upsert(points).await?;
            }
            store.delete_stale(attachment_key, &item.fingerprint).await?;
            Ok(Written {
                chunks: chunks.len(),
                enrichment,
            })
        }
        Action::UpdateMetadata => {
            store.delete_stale(attachment_key, &item.fingerprint).await?;
            store.set_parent(attachment_key, &parent_item, &index::parent_hash(&parent_item)).await?;
            Ok(Written::NONE)
        }
        Action::Unchanged | Action::Skip => Ok(Written::NONE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexed(fingerprints: &[&str], hashes: &[&str]) -> IndexedAttachment {
        IndexedAttachment {
            fingerprints: fingerprints.iter().map(|value| (*value).to_owned()).collect(),
            parent_hashes: hashes.iter().map(|value| (*value).to_owned()).collect(),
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
            "index: summary: indexed=2 reindexed=0 updated-metadata=0 unchanged=1 skipped=0 deleted=0 failed=0 \
             refused-deletions=0"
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

    #[test]
    fn outcome_lines_are_single_line_and_labelled() {
        let ok = Outcome {
            action: Action::Index,
            title: "A\nTitle".into(),
            attachment_key: "ABCD2345".into(),
            result: Ok(12),
            enrichment: None,
            elapsed: Duration::from_millis(1500),
        };
        assert_eq!(ok.line(), "index: index A Title [ABCD2345] 12 chunks (1.5s)");
        let enriched = Outcome {
            enrichment: Some(EnrichStats {
                requests: 3,
                cache_hits: 9,
            }),
            ..ok
        };
        assert_eq!(
            enriched.line(),
            "index: index A Title [ABCD2345] 12 chunks (enrichment: 3 requests, 9 cached) (1.5s)"
        );
        let failed = Outcome {
            result: Err("boom\nbad".into()),
            action: Action::Reindex,
            ..enriched
        };
        assert_eq!(failed.line(), "index: reindex A Title [ABCD2345] FAILED: boom bad (1.5s)");
    }
}
