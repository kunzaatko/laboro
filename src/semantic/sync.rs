//! `index sync`: converge the Qdrant collection to the Zotero library.
//!
//! Per target, [`classify`] compares the attachment's fingerprint with what the
//! collection stores; only changed targets are extracted, chunked, embedded and
//! upserted, then their stale points are deleted. Every write is idempotent
//! (deterministic point IDs), so a rerun after any interruption converges.
//! [`plan_deletions`] decides which indexed attachments an unscoped sync removes.
//!
//! Targets run through the concurrent [`pipeline`]: extraction runs ahead while earlier targets
//! are chunked, enriched, embedded and written. An attachment's points are upserted only once all
//! of them are embedded, a failure fails only its attachment, and deletions of absent attachments
//! run after every target has finished.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::semantic::embedding::{EmbeddingClient, EmbeddingConfig};
use crate::semantic::enrich::{EnrichStats, Enricher, EnrichmentConfig};
use crate::semantic::extract::{
    ExtractPlan, ExtractService, ITEM_NOT_FOUND, Prepared, SelectorUnion, TargetRow, TargetStatus, no_chunks,
};
use crate::semantic::index::{self, FingerprintInputs, IndexStamp};
use crate::semantic::links::AttachmentLinks;
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::{CHUNKER_VERSION, ChunkingConfig, chunk_document};
use crate::semantic::mineru::document;
use crate::semantic::pages::PageCount;
use crate::semantic::payload::{attachment_payload, parent_item_payload};
use crate::semantic::pipeline;
use crate::semantic::progress::{Lane, Progress, Stage, Step, TargetId, TargetWeight};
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
}

impl Action {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Reindex => "reindex",
            Self::UpdateMetadata => "update-metadata",
            Self::Unchanged => "unchanged",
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

    /// Label and count rows for the summary table, in the order of [`Summary::line`].
    pub(crate) fn rows(&self) -> [(&'static str, usize); 8] {
        [
            ("indexed", self.indexed),
            ("reindexed", self.reindexed),
            ("updated metadata", self.metadata_updated),
            ("unchanged", self.unchanged),
            ("skipped", self.skipped),
            ("deleted", self.deleted),
            ("failed", self.failed),
            ("refused deletions", self.refused_deletions),
        ]
    }

    /// Counts one finished target: its action when it succeeded, a failure otherwise.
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
        }
    }
}

struct Planned<'a> {
    row: &'a TargetRow,
    fingerprint: String,
    action: Action,
}

impl Planned<'_> {
    /// The target is (re-)embedded and has no cached MinerU result yet.
    fn needs_extraction(&self) -> bool {
        self.action.needs_embedding() && !self.row.is_cached()
    }
}

/// What sync would do with a listing: the classified targets, the report lines of the rows that
/// are no targets, and the deletion check of an unscoped sync. Pure: the dry run, the write run
/// and `index status` all classify through it.
pub(crate) struct Classification<'a> {
    planned: Vec<Planned<'a>>,
    /// Lines for failed listings or lookups and for skipped attachments, in listing order.
    notes: Vec<String>,
    failed: usize,
    skipped: usize,
    deletion: Option<Deletion>,
}

/// Classifies every listed row against the collection `state`. `dimension` is the dense size the
/// fingerprints use (`None` while no collection exists); `all` enables the deletion check.
pub(crate) fn classify_targets<'a>(
    plan: &'a ExtractPlan,
    state: &BTreeMap<String, IndexedAttachment>,
    dimension: Option<usize>,
    settings: &Settings<'_>,
    all: bool,
    force: bool,
) -> Classification<'a> {
    let mut classification = Classification {
        planned: Vec::new(),
        notes: Vec::new(),
        failed: 0,
        skipped: 0,
        deletion: None,
    };
    for row in &plan.rows {
        let Some(prepared) = &row.prepared else {
            // Rows without a key come from failed listings or lookups; the rest are skipped.
            if row.attachment_key.is_empty() {
                classification.failed += 1;
                classification.notes.push(match (&row.selector, row.status) {
                    (Some(selector), TargetStatus::Unavailable(ITEM_NOT_FOUND)) => {
                        format!("index: no Zotero item matches '{}'", safe_text(selector))
                    }
                    (Some(selector), _) => format!("index: FAILED looking up item '{}'", safe_text(selector)),
                    (None, _) => {
                        format!("index: FAILED listing parent {} (attachments could not be read)", row.parent_key)
                    }
                });
            } else {
                classification.skipped += 1;
                classification
                    .notes
                    .push(format!("index: skip [{}] (not an indexable PDF or file unavailable)", row.attachment_key));
            }
            continue;
        };
        let fingerprint = fingerprint_for(prepared, settings, dimension.unwrap_or(0));
        let parent_item = parent_item_payload(&prepared.parent.data);
        let links = AttachmentLinks::new(settings.library, &prepared.parent.key, &row.attachment_key);
        let action = classify(&fingerprint, &index::parent_hash(&parent_item, &links), state.get(&row.attachment_key));
        classification.planned.push(Planned {
            row,
            fingerprint,
            action,
        });
    }
    classification.deletion = all.then(|| {
        let listed: BTreeSet<String> = plan
            .rows
            .iter()
            .filter(|row| !row.attachment_key.is_empty() && row.status != TargetStatus::Skipped)
            .map(|row| row.attachment_key.clone())
            .collect();
        let complete = plan.rows.iter().all(|row| !row.attachment_key.is_empty());
        plan_deletions(&listed, state, complete, force)
    });
    classification
}

impl Classification<'_> {
    /// The counts `index status` reports. Classify with `force` so that the deletion check counts
    /// every attachment missing from the listing instead of refusing.
    pub(crate) fn coverage(&self) -> Coverage {
        Coverage::count(self.planned.iter().map(|item| item.action), self.skipped, self.failed, self.deletion.as_ref())
    }
}

/// How much of the selected part of the library the collection covers.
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
                .then(|| summary.unchanged as f64 * 100.0 / pdf_attachments as f64),
        }
    }
}

/// Runs a sync (or its dry run) and reports each target through `progress`.
pub(crate) async fn run<S: IndexingSource>(
    service: &ExtractService<S>,
    store: &QdrantStore,
    settings: &Settings<'_>,
    selectors: &SelectorUnion,
    mode: Mode<'_>,
    progress: &dyn Progress,
) -> anyhow::Result<Summary> {
    let plan = service.plan(selectors, progress).await.context("listing Zotero targets failed")?;

    let (dimension, state) = match &mode {
        Mode::DryRun => collection_state(store, settings.embedding, progress).await?,
        Mode::Write {
            embedder,
            rebuild,
            ..
        } => {
            let dimension = embedder.resolve_dimension().await?;
            progress.step(Step::ConnectingQdrant);
            if *rebuild {
                store.recreate(dimension, settings.keyword).await?;
            } else {
                store.ensure_collection(dimension, settings.keyword).await?;
            }
            progress.step(Step::ReadingCollection);
            (Some(dimension), store.indexed_state().await?)
        }
    };

    let force = matches!(
        mode,
        Mode::Write {
            force: true,
            ..
        }
    );
    let Classification {
        planned,
        notes,
        failed,
        skipped,
        deletion,
    } = classify_targets(&plan, &state, dimension, settings, selectors.all, force);
    let mut summary = Summary {
        failed,
        skipped,
        ..Summary::default()
    };
    for note in &notes {
        progress.note(note);
    }

    let Mode::Write {
        embedder,
        enricher,
        ..
    } = mode
    else {
        // Dry run: print the plan and the totals only.
        for item in &planned {
            progress.note(&format!(
                "{:<15} {} [{}]{}",
                item.action.label(),
                safe_text(item.row.parent_title.as_deref().unwrap_or("(untitled)")),
                item.row.attachment_key,
                if item.needs_extraction() {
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
                    progress.note(&format!("{:<15} [{key}]", "delete"));
                }
                summary.deleted = keys.len();
            }
            Some(Deletion::Refused(count)) => {
                progress.note(&format!("deletion of {count} attachments would be refused without --force"));
                summary.refused_deletions = count;
            }
            Some(Deletion::IncompleteListing) => {
                progress.note("deletion skipped: the attachment listing is incomplete");
            }
            None => {}
        }
        return Ok(summary);
    };

    if planned.iter().any(Planned::needs_extraction) {
        progress.step(Step::CheckingMineru);
        service.ensure_server().await?;
    }
    summary.unchanged = planned.iter().filter(|item| item.action == Action::Unchanged).count();
    let targets: Vec<(TargetId, &Planned<'_>)> =
        planned.iter().enumerate().filter(|(_, item)| item.action != Action::Unchanged).collect();
    progress.planned(&weigh(service, &targets, progress).await);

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
        store,
        embedder,
        enricher,
        settings,
        planned: &planned,
        cancel: &cancel,
        progress,
    };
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
            let (result, enrichment) = match finished.result {
                Ok(written) => (Ok(written.chunks), written.enrichment),
                Err(error) => (Err(format!("{error:#}")), None),
            };
            let outcome = Outcome {
                action: item.action,
                title: item.row.parent_title.clone().unwrap_or_else(|| "(untitled)".to_owned()),
                attachment_key: item.row.attachment_key.clone(),
                result,
                enrichment,
                elapsed: finished.started.elapsed(),
            };
            summary.record(item.action, outcome.result.is_ok());
            progress.finished(finished.id, Some(&outcome.line()));
        },
    )
    .await;
    listener.abort();

    match deletion {
        Some(Deletion::Delete(keys)) if !keys.is_empty() => {
            store.delete_attachments(&keys).await?;
            summary.deleted = keys.len();
        }
        Some(Deletion::Refused(count)) => {
            progress.note(&format!("index: refused to delete {count} attachments; rerun with --force if intended"));
            summary.refused_deletions = count;
        }
        Some(Deletion::IncompleteListing) => {
            progress.note("index: deletion skipped: the attachment listing is incomplete");
        }
        _ => {}
    }
    Ok(summary)
}

/// The targets' weights: pages for the ones to embed, one unit for metadata updates.
async fn weigh<S: IndexingSource>(
    service: &ExtractService<S>,
    targets: &[(TargetId, &Planned<'_>)],
    progress: &dyn Progress,
) -> Vec<TargetWeight> {
    let embedded: Vec<(TargetId, &TargetRow)> =
        targets.iter().filter(|(_, item)| item.action.needs_embedding()).map(|(id, item)| (*id, item.row)).collect();
    let counts: BTreeMap<TargetId, PageCount> = service.weigh(&embedded, progress).await.into_iter().collect();
    targets
        .iter()
        .map(|(id, item)| {
            let count = counts.get(id).copied().unwrap_or(PageCount::exact(1));
            TargetWeight {
                id: *id,
                pages: count.pages,
                estimated: count.estimated,
                extract: item.needs_extraction(),
                write: true,
            }
        })
        .collect()
}

/// Read-only view of the collection for dry runs and `index status`: the dense size fingerprints
/// use (`[embedding].dimensions`, else the collection's) and the indexed state, both empty when the
/// collection is absent. Never contacts the embedding endpoint.
pub(crate) async fn collection_state(
    store: &QdrantStore,
    embedding: &EmbeddingConfig,
    progress: &dyn Progress,
) -> anyhow::Result<(Option<usize>, BTreeMap<String, IndexedAttachment>)> {
    progress.step(Step::ConnectingQdrant);
    if !store.collection_exists().await? {
        return Ok((None, BTreeMap::new()));
    }
    let existing = store.dense_dimension().await?;
    let dimension = embedding.dimensions.map(|dimensions| dimensions as usize).or(existing.map(|size| size as usize));
    progress.step(Step::ReadingCollection);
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

/// A target on its way to the processing lane.
struct Job {
    id: TargetId,
    /// When the extraction lane started the target; `None` for cached targets.
    extracted: Option<Instant>,
}

/// A target's end: what it wrote, or why it failed.
struct Finished {
    id: TargetId,
    started: Instant,
    result: anyhow::Result<Written>,
}

/// The services and plan one write run shares between its targets.
struct Run<'a, S> {
    service: &'a ExtractService<S>,
    store: &'a QdrantStore,
    embedder: &'a EmbeddingClient,
    enricher: Option<&'a Enricher>,
    settings: &'a Settings<'a>,
    planned: &'a [Planned<'a>],
    cancel: &'a CancellationToken,
    progress: &'a dyn Progress,
}

impl<S: IndexingSource> Run<'_, S> {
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
        match self.service.extract_target(id, prepared, self.cancel, self.progress).await {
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

    /// Performs the action's writes for one target. Points are upserted only after all of them
    /// are embedded; an interruption before that writes nothing.
    async fn write(&self, id: TargetId, item: &Planned<'_>) -> anyhow::Result<Written> {
        let attachment_key = item.row.attachment_key.as_str();
        let prepared = item.row.prepared.as_ref().context("target was not inspected")?;
        let parent_item = parent_item_payload(&prepared.parent.data);
        let links = AttachmentLinks::new(self.settings.library, &prepared.parent.key, attachment_key);
        let progress = self.progress;
        match item.action {
            Action::Index | Action::Reindex => {
                let target = TargetContext {
                    attachment_key,
                    fingerprint: &item.fingerprint,
                    title: prepared.parent.title().unwrap_or_default(),
                    parent_item: &parent_item,
                    attachment: attachment_payload(&prepared.metadata.data),
                    links: &links,
                };
                let embedded = async {
                    progress.stage(id, Stage::Read);
                    let structured = self.service.read_cached(prepared).await?;
                    embed_target(structured, &target, self.embedder, self.enricher, self.settings, id, progress).await
                };
                let embedded = tokio::select! {
                    embedded = embedded => embedded?,
                    () = self.cancel.cancelled() => anyhow::bail!("cancelled"),
                };
                progress.stage(id, Stage::Write);
                if !embedded.points.is_empty() {
                    self.store.upsert(embedded.points).await?;
                }
                self.store.delete_stale(attachment_key, &item.fingerprint).await?;
                progress.advance(id, Lane::Write, 1);
                Ok(Written {
                    chunks: embedded.chunks,
                    enrichment: embedded.enrichment,
                })
            }
            Action::UpdateMetadata => {
                progress.stage(id, Stage::Write);
                self.store.delete_stale(attachment_key, &item.fingerprint).await?;
                let hash = index::parent_hash(&parent_item, &links);
                self.store.set_parent(attachment_key, &parent_item, &links, &hash).await?;
                progress.advance(id, Lane::Write, 1);
                Ok(Written::NONE)
            }
            Action::Unchanged => Ok(Written::NONE),
        }
    }
}

/// The payload inputs of one target.
struct TargetContext<'a> {
    attachment_key: &'a str,
    fingerprint: &'a str,
    /// The parent item's title, used by enrichment prompts and embedded text.
    title: &'a str,
    parent_item: &'a Value,
    attachment: Value,
    links: &'a AttachmentLinks,
}

/// A target's points, every one with its vector.
struct Embedded {
    points: Vec<Point>,
    chunks: usize,
    enrichment: Option<EnrichStats>,
}

/// Chunks, enriches and embeds one target's `structured_content.json` into its complete set of
/// points. Fails without a partial result: nothing is written for a target whose enrichment or any
/// embedding request fails.
async fn embed_target(
    structured: Vec<u8>,
    target: &TargetContext<'_>,
    embedder: &EmbeddingClient,
    enricher: Option<&Enricher>,
    settings: &Settings<'_>,
    id: TargetId,
    progress: &dyn Progress,
) -> anyhow::Result<Embedded> {
    progress.stage(id, Stage::Chunk);
    let chunking = settings.chunking.clone();
    let (mut chunks, producer_version) = tokio::task::spawn_blocking(move || {
        document::parse(&structured).map(|parsed| (chunk_document(&parsed, &chunking), parsed.producer_version))
    })
    .await
    .context("chunking task failed")??;
    if chunks.is_empty() {
        // Leaves the attachment's existing points untouched.
        return Err(no_chunks(settings.mineru).into());
    }
    // A failed enrichment fails the attachment before anything is written.
    let enrichment = match enricher {
        Some(enricher) => {
            progress.stage(id, Stage::Enrich);
            Some(enricher.enrich(target.title, &mut chunks, id, progress).await.context("enrichment failed")?)
        }
        None => None,
    };
    let texts: Vec<String> = chunks
        .iter()
        .map(|chunk| {
            index::document_text(
                &settings.embedding.document_prefix,
                target.title,
                &settings.embedding.embed_parts,
                chunk,
            )
        })
        .collect();
    progress.stage(id, Stage::Embed);
    progress.queued(id, Lane::Embed, texts.len() as u64);
    let vectors = embedder.embed_with(&texts, &|count| progress.advance(id, Lane::Embed, count as u64)).await?;
    let indexed_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let stamp = IndexStamp {
        fingerprint: target.fingerprint,
        chunker_version: CHUNKER_VERSION,
        embedding_model: &settings.embedding.model,
        indexed_at: &indexed_at,
    };
    let points = chunks
        .iter()
        .zip(vectors)
        .map(|(chunk, vector)| Point {
            id: index::point_id(settings.library, target.attachment_key, target.fingerprint, chunk.ordinal),
            vector,
            payload: index::compose_payload(
                target.parent_item,
                &target.attachment,
                target.links,
                chunk,
                chunks.len(),
                producer_version.as_deref(),
                &stamp,
            ),
        })
        .collect();
    Ok(Embedded {
        points,
        chunks: chunks.len(),
        enrichment,
    })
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

    mod embedding {
        use std::sync::Mutex;

        use httpmock::prelude::*;
        use serde_json::json;

        use super::*;
        use crate::semantic::mineru::{MineruOcrMode, MineruTier};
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
        }

        struct Fixture {
            embedding: EmbeddingConfig,
            mineru: MineruConfig,
            chunking: ChunkingConfig,
            keyword: KeywordConfig,
        }

        impl Fixture {
            fn new(server: &MockServer) -> Self {
                Self {
                    embedding: EmbeddingConfig {
                        base_url: server.url("/v1/").parse().expect("url"),
                        model: "m".into(),
                        api_key_env: None,
                        dimensions: Some(2),
                        batch_size: 1,
                        concurrency: 4,
                        query_prefix: String::new(),
                        document_prefix: String::new(),
                        embed_parts: Vec::new(),
                    },
                    mineru: MineruConfig {
                        url: "http://127.0.0.1:8000".parse().expect("url"),
                        api_key_env: None,
                        tier: MineruTier::Standard,
                        ocr_mode: MineruOcrMode::Txt,
                        timeout: Duration::from_secs(1),
                        poll_interval: Duration::from_millis(1),
                        concurrency: 2,
                    },
                    chunking: ChunkingConfig::default(),
                    keyword: KeywordConfig::default(),
                }
            }

            fn settings(&self) -> Settings<'_> {
                Settings {
                    library: LibraryIdentity::new(LibraryType::Users, 0),
                    embedding: &self.embedding,
                    mineru: &self.mineru,
                    chunking: &self.chunking,
                    enrichment: None,
                    keyword: &self.keyword,
                }
            }

            /// The texts the fixture's chunks are embedded as, in order.
            fn texts(&self) -> Vec<String> {
                let parsed = document::parse(STRUCTURED).expect("fixture parses");
                chunk_document(&parsed, &self.chunking)
                    .iter()
                    .map(|chunk| index::document_text("", "A Paper", &[], chunk))
                    .collect()
            }
        }

        async fn embed(fixture: &Fixture, progress: &dyn Progress) -> anyhow::Result<Embedded> {
            let parent_item = json!({"key": "PARENT01", "version": 1, "title": "A Paper"});
            let links = AttachmentLinks::new(fixture.settings().library, "PARENT01", "ABCD2345");
            let target = TargetContext {
                attachment_key: "ABCD2345",
                fingerprint: "fp",
                title: "A Paper",
                parent_item: &parent_item,
                attachment: json!({"key": "ABCD2345"}),
                links: &links,
            };
            let embedder = EmbeddingClient::new(&fixture.embedding, None).expect("client");
            embed_target(STRUCTURED.to_vec(), &target, &embedder, None, &fixture.settings(), 0, progress).await
        }

        #[tokio::test]
        async fn a_target_yields_all_of_its_points_or_none() {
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
            // Every later batch is rejected: the target must fail as a whole.
            let rest = server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(400).body("rejected");
            });
            let error = embed(&fixture, &NoProgress).await.err().expect("a failed batch fails the target");
            assert!(format!("{error:#}").contains("rejected"), "{error:#}");
            first.assert_calls(1);
            assert!(rest.calls() >= 1);
        }

        #[tokio::test]
        async fn every_chunk_gets_its_vector_before_the_points_are_returned() {
            let server = MockServer::start();
            let fixture = Fixture::new(&server);
            let mock = server.mock(|when, then| {
                when.method(POST).path("/v1/embeddings");
                then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [0.5, 0.5]}]}));
            });
            let recorder = Recorder::default();
            let embedded = embed(&fixture, &recorder).await.expect("embeds");
            let chunks = fixture.texts().len();
            assert_eq!(embedded.chunks, chunks);
            assert_eq!(embedded.points.len(), chunks);
            assert!(embedded.points.iter().all(|point| point.vector == [0.5, 0.5]));
            let ids: BTreeSet<&str> = embedded.points.iter().map(|point| point.id.as_str()).collect();
            assert_eq!(ids.len(), chunks, "point IDs are distinct");
            mock.assert_calls(chunks);
            let events = recorder.0.into_inner().expect("lock");
            assert_eq!(events.first(), Some(&(Lane::Embed, "queued", chunks as u64)));
            let advanced: u64 =
                events.iter().filter(|(_, kind, _)| *kind == "advance").map(|(_, _, units)| units).sum();
            assert_eq!(advanced, chunks as u64, "the embed lane counts every chunk once");
        }
    }
}
