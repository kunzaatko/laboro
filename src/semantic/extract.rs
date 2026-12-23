//! Extraction stage: resolve selectors to PDF attachment targets, report each
//! target's cache status, and extract the ones without a valid cache entry.
//!
//! Extraction success is the presence of a valid cache entry; failures are
//! reported per target and nothing else is recorded. Rerunning converges.
//! Planning looks targets up concurrently ([`PLANNING_CONCURRENCY`]) and keeps
//! the result order deterministic; `index extract` runs the pipeline's
//! extraction lane only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use futures::{StreamExt as _, stream};

use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::semantic::cache::{self, CacheError, CacheKey, MineruCache};
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::{ChunkingConfig, chunk_document};
use crate::semantic::mineru::client::{MineruClient, MineruError};
use crate::semantic::mineru::document::{self, DocumentError};
use crate::semantic::pages::{self, PageCount};
use crate::semantic::pipeline::{self, PLANNING_CONCURRENCY};
use crate::semantic::progress::{Change, Lane, MineruEvent, Progress, Row, Stage, Step, TargetId, TargetWeight};
use crate::text::safe_text;
use crate::zotero::contracts::ReadError;
use crate::zotero::driver::ZoteroDriver;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, ResolvedAttachmentMetadata, ResolvedParentItem, SourceOutcome,
};
use crate::zotero::transport::ZoteroApiError;

/// The error for a document that yields no chunks, naming the settings that may explain it.
pub(crate) fn no_chunks(config: &MineruConfig) -> ExtractError {
    ExtractError::NoChunks {
        tier: config.tier.as_str(),
        ocr_mode: config.ocr_mode.as_str(),
    }
}

/// Status reason of a selector that matched no Zotero item.
pub(crate) const ITEM_NOT_FOUND: &str = "item_not_found";

fn is_not_found(error: &IndexingSourceError) -> bool {
    matches!(
        error,
        IndexingSourceError::ParentNotFound
            | IndexingSourceError::Read(ReadError(ZoteroApiError::Api {
                status: 404,
                ..
            }))
    )
}

#[derive(Debug, Error)]
pub(crate) enum ExtractError {
    #[error("select at least one target with --all, --item, or --collection")]
    NoSelectors,
    #[error("item selector must not be empty")]
    EmptyItemSelector,
    #[error(transparent)]
    Source(#[from] IndexingSourceError),
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error(transparent)]
    Mineru(#[from] MineruError),
    #[error("MinerU result is unusable: {0}")]
    Document(#[from] DocumentError),
    #[error("source metadata identity does not match the selected target")]
    IdentityMismatch,
    #[error("reading attachment bytes failed: {0}")]
    Bytes(String),
    #[error("{0}")]
    Server(String),
    #[error("cancelled")]
    Cancelled,
    #[error("attachment changed after planning; retry")]
    SourceChanged,
    #[error("blocking operation failed: {0}")]
    Blocking(String),
    #[error(
        "extraction yielded no text chunks (MinerU tier `{tier}`, ocr_mode `{ocr_mode}`); for scanned PDFs use \
         ocr_mode = \"auto\" or \"ocr\""
    )]
    NoChunks {
        tier: &'static str,
        ocr_mode: &'static str,
    },
}

/// The validated union of selector values from repeated Clap options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SelectorUnion {
    pub(crate) collections: Vec<String>,
    pub(crate) items: Vec<String>,
    pub(crate) all: bool,
}

impl SelectorUnion {
    /// Builds the union, preserving first-seen order while dropping repeats.
    pub(crate) fn new(collections: &[String], items: &[String], all: bool) -> Self {
        let dedup = |values: &[String]| {
            let mut seen = BTreeSet::new();
            values.iter().filter(|value| seen.insert(*value)).cloned().collect()
        };
        Self {
            collections: dedup(collections),
            items: dedup(items),
            all,
        }
    }

    pub(crate) fn require_selection(&self) -> Result<(), ExtractError> {
        if self.all || !self.collections.is_empty() || !self.items.is_empty() {
            Ok(())
        } else {
            Err(ExtractError::NoSelectors)
        }
    }
}

/// What extraction would do (or did) for one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetStatus {
    /// A valid cache entry already exists.
    Cached,
    /// No valid entry; extraction reads bytes from the labelled source.
    NeedsExtraction(&'static str),
    /// Not an extraction target (not a compatible PDF attachment).
    Skipped,
    /// Carries the exclusion tag.
    Excluded,
    /// The target could not be inspected; the reason is a stable label.
    Unavailable(&'static str),
}

/// One planned target with safe display facts.
#[derive(Debug)]
pub(crate) struct TargetRow {
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    /// Set only when an item selector could not be resolved into a target.
    pub(crate) selector: Option<String>,
    pub(crate) parent_title: Option<String>,
    pub(crate) attachment_title: Option<String>,
    pub(crate) filename: Option<String>,
    pub(crate) byte_length: Option<u64>,
    pub(crate) status: TargetStatus,
    pub(crate) prepared: Option<Prepared>,
}

/// An inspected target: everything sync needs beyond the display facts.
#[derive(Debug)]
pub(crate) struct Prepared {
    pub(crate) parent: ResolvedParentItem,
    pub(crate) metadata: ResolvedAttachmentMetadata,
    pub(crate) key: CacheKey,
    /// The local PDF of a target that needs extraction, for its page count. Never displayed.
    pub(crate) local_path: Option<PathBuf>,
}

impl TargetRow {
    /// An uninspected row: unavailable until planning fills it in.
    pub(crate) fn new(parent_key: String, attachment_key: String) -> Self {
        Self {
            parent_key,
            attachment_key,
            selector: None,
            parent_title: None,
            attachment_title: None,
            filename: None,
            byte_length: None,
            status: TargetStatus::Unavailable("target_unavailable"),
            prepared: None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct ExtractPlan {
    pub(crate) rows: Vec<TargetRow>,
    /// The resolved parent items in scope, once each and sorted by key, with or without
    /// attachments (document points cover them all).
    pub(crate) parents: Vec<ResolvedParentItem>,
    /// Keys whose points every sync removes, whatever the selection: items in Zotero's trash with
    /// their children, and the excluded items and attachments of the listing.
    pub(crate) withdrawn: BTreeMap<String, Withdrawn>,
    /// The listed parents carrying the exclusion tag.
    pub(crate) excluded: Vec<ResolvedParentItem>,
}

/// Why a key's points are removed whatever the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Withdrawn {
    Trashed,
    Excluded,
}

impl Withdrawn {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Trashed => "in trash",
            Self::Excluded => "excluded",
        }
    }
}

/// Whether an item's or attachment's `data` carries `tag`.
pub(crate) fn has_tag(data: &serde_json::Value, tag: &str) -> bool {
    data.get("tags")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|tags| tags.iter().any(|entry| entry.get("tag").and_then(serde_json::Value::as_str) == Some(tag)))
}

impl ExtractPlan {
    /// True when any target could not be inspected.
    pub(crate) fn has_failures(&self) -> bool {
        self.rows.iter().any(|row| matches!(row.status, TargetStatus::Unavailable(_)))
    }

    /// True when at least one target is a cache miss that extraction would process.
    pub(crate) fn needs_extraction(&self) -> bool {
        self.rows.iter().any(|row| matches!(row.status, TargetStatus::NeedsExtraction(_)))
    }
}

impl TargetRow {
    /// The target's cache entry exists, so no MinerU request is needed.
    pub(crate) fn is_cached(&self) -> bool {
        self.status == TargetStatus::Cached
    }

    /// The parent title and attachment key, for progress displays.
    pub(crate) fn label(&self) -> String {
        format!("{} [{}]", safe_text(self.parent_title.as_deref().unwrap_or("(untitled)")), self.attachment_key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OutcomeKind {
    Extracted,
    Cached,
    Skipped,
    Failed,
}

/// The terminal result of one target; `index extract --json` prints it as is.
#[derive(Debug, serde::Serialize)]
pub(crate) struct TargetOutcome {
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) title: Option<String>,
    #[serde(rename = "status")]
    pub(crate) kind: OutcomeKind,
    pub(crate) message: String,
    /// How long an extraction took; only on the row.
    #[serde(skip)]
    pub(crate) elapsed: Option<std::time::Duration>,
}

impl TargetOutcome {
    /// The result row, in the columns of `index sync`'s rows: no secrets and no local paths.
    pub(crate) fn row(&self) -> Row {
        let message = safe_text(&self.message);
        let (change, action, detail) = match self.kind {
            OutcomeKind::Extracted => (Change::Add, "extract", message),
            OutcomeKind::Cached => (Change::Same, "cached", String::new()),
            OutcomeKind::Skipped => (Change::Same, "skip", message),
            OutcomeKind::Failed => (Change::Fail, "extract", format!("FAILED: {message}")),
        };
        let key = (!self.attachment_key.is_empty()).then(|| format!("[{}]", self.attachment_key));
        let elapsed = self.elapsed.map(|elapsed| format!("({})", crate::format::duration(elapsed)));
        Row {
            change,
            head: format!("{action:<15}"),
            title: Some(self.title.as_deref().map_or_else(|| "(untitled)".to_owned(), safe_text)),
            tail: [key, Some(detail), elapsed]
                .into_iter()
                .flatten()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    fn new(row: &TargetRow, kind: OutcomeKind, message: impl Into<String>) -> Self {
        Self {
            parent_key: row.parent_key.clone(),
            attachment_key: row.attachment_key.clone(),
            // A failed lookup has no keys or title: its selector names it.
            title: row.parent_title.clone().or_else(|| row.selector.clone()),
            kind,
            message: message.into(),
            elapsed: None,
        }
    }
}

pub(crate) struct ExtractService {
    source: ZoteroDriver,
    cache: Arc<MineruCache>,
    client: MineruClient,
    config: MineruConfig,
    chunking: ChunkingConfig,
    /// The exclusion tag.
    exclude: String,
}

impl ExtractService {
    pub(crate) fn new(
        source: ZoteroDriver,
        cache_dir: PathBuf,
        config: MineruConfig,
        chunking: ChunkingConfig,
        api_key: Option<secrecy::SecretString>,
        exclude: String,
    ) -> Result<Self, ExtractError> {
        Ok(Self {
            source,
            cache: Arc::new(MineruCache::new(cache_dir)),
            client: MineruClient::new(&config, api_key)?,
            config,
            chunking,
            exclude,
        })
    }

    /// The Zotero driver the plans are read through.
    pub(crate) fn source(&self) -> &ZoteroDriver {
        &self.source
    }

    /// Fails before any attachment is processed when the MinerU server is not
    /// usable. Only call it when the plan has cache misses.
    pub(crate) async fn ensure_server(&self) -> Result<(), ExtractError> {
        self.client
            .health()
            .await
            .map_err(|error| ExtractError::Server(format!("{error}; start one with `just mineru-serve`")))
    }

    /// Resolves the selectors into targets and inspects each one's cache
    /// status. Never opens Web byte streams and never writes. Lookups run
    /// concurrently; the rows come out sorted by parent and attachment key.
    pub(crate) async fn plan(
        &self,
        selectors: &SelectorUnion,
        progress: &dyn Progress,
    ) -> Result<ExtractPlan, ExtractError> {
        selectors.require_selection()?;
        let mut rows = Vec::new();
        progress.step(Step::ListingLibrary);
        let (excluded, parents): (Vec<_>, Vec<_>) = self
            .resolve_parents(selectors, &mut rows)
            .await?
            .into_iter()
            .partition(|parent| has_tag(&parent.data, &self.exclude));
        let mut withdrawn: BTreeMap<String, Withdrawn> =
            self.source.trashed_keys().await?.into_iter().map(|key| (key, Withdrawn::Trashed)).collect();
        for parent in &excluded {
            withdrawn.insert(parent.key.clone(), Withdrawn::Excluded);
        }
        let mut items: BTreeMap<String, ResolvedParentItem> = BTreeMap::new();
        for parent in &parents {
            items.entry(parent.key.clone()).or_insert_with(|| ResolvedParentItem {
                selected_attachment_key: None,
                prefetched: None,
                ..parent.clone()
            });
        }
        let total = parents.len();
        let mut done = 0;
        progress.step(Step::ListingAttachments {
            done,
            total,
        });
        let listings: Vec<_> = stream::iter(&parents)
            .map(|parent| async move { (parent, self.source.attachment_metadata(parent).await) })
            .buffered(PLANNING_CONCURRENCY)
            .inspect(|_| {
                done += 1;
                progress.step(Step::ListingAttachments {
                    done,
                    total,
                });
            })
            .collect()
            .await;
        let mut seen = BTreeSet::new();
        let mut pending = Vec::new();
        for (parent, listing) in listings {
            let Ok(metadata) = listing else {
                rows.push(TargetRow::new(parent.key.clone(), String::new()));
                continue;
            };
            for resolution in metadata {
                if seen.insert((parent.key.clone(), resolution.key.clone())) {
                    pending.push((parent, resolution.key, resolution.result));
                }
            }
        }
        let total = pending.len();
        let mut done = 0;
        progress.step(Step::InspectingAttachments {
            done,
            total,
        });
        let inspected: Vec<TargetRow> = stream::iter(pending)
            .map(|(parent, key, result)| self.plan_target(parent, key, result))
            .buffered(PLANNING_CONCURRENCY)
            .inspect(|_| {
                done += 1;
                progress.step(Step::InspectingAttachments {
                    done,
                    total,
                });
            })
            .collect()
            .await;
        for row in &inspected {
            if row.status == TargetStatus::Excluded {
                withdrawn.insert(row.attachment_key.clone(), Withdrawn::Excluded);
            }
        }
        rows.extend(inspected);
        rows.sort_by(|left, right| {
            (&left.parent_key, &left.attachment_key, &left.selector).cmp(&(
                &right.parent_key,
                &right.attachment_key,
                &right.selector,
            ))
        });
        Ok(ExtractPlan {
            rows,
            parents: items.into_values().collect(),
            withdrawn,
            excluded,
        })
    }

    async fn resolve_parents(
        &self,
        selectors: &SelectorUnion,
        rows: &mut Vec<TargetRow>,
    ) -> Result<Vec<ResolvedParentItem>, ExtractError> {
        if selectors.all {
            return Ok(self.source.all_parents().await?);
        }
        let mut parents = Vec::new();
        for name in &selectors.collections {
            parents.extend(self.source.collection_parents(name).await?);
        }
        let parsed: Vec<(&String, ItemSelector)> =
            selectors.items.iter().map(|item| (item, ItemSelector::parse(item))).collect();
        if parsed.iter().any(|(_, selector)| selector.is_empty()) {
            return Err(ExtractError::EmptyItemSelector);
        }
        // Keys are read in batches; citation keys and titles are searched one by one.
        let mut keys: Vec<String> = parsed
            .iter()
            .filter_map(|(_, selector)| match selector {
                ItemSelector::Key(key) => Some(key.clone()),
                ItemSelector::CitationKeyOrTitle(_) => None,
            })
            .collect();
        keys.sort();
        keys.dedup();
        let mut by_key: BTreeMap<String, Result<ResolvedParentItem, IndexingSourceError>> = if keys.is_empty() {
            BTreeMap::new()
        } else {
            self.source.resolve_parent_keys(&keys).await?.into_iter().collect()
        };
        for (item, selector) in &parsed {
            let resolved = match selector {
                ItemSelector::Key(key) => match by_key.remove(key) {
                    Some(result) => result,
                    // A repeated key: its first occurrence already resolved it.
                    None => continue,
                },
                ItemSelector::CitationKeyOrTitle(_) => self.source.resolve_parent(selector).await,
            };
            match resolved {
                Ok(parent) => parents.push(parent),
                Err(
                    error @ (IndexingSourceError::AmbiguousTitle {
                        ..
                    }
                    | IndexingSourceError::AmbiguousCitationKey {
                        ..
                    }
                    | IndexingSourceError::AmbiguousCollection {
                        ..
                    }
                    | IndexingSourceError::CollectionNotFound(_)),
                ) => return Err(error.into()),
                Err(error) => {
                    let mut row = TargetRow::new(String::new(), String::new());
                    row.selector = Some((*item).clone());
                    row.status = TargetStatus::Unavailable(if is_not_found(&error) {
                        ITEM_NOT_FOUND
                    } else {
                        "item_lookup_unavailable"
                    });
                    rows.push(row);
                }
            }
        }
        // A whole-parent selection dominates attachment pins; distinct pins
        // otherwise stay until attachment-level deduplication.
        let whole: BTreeSet<_> =
            parents.iter().filter(|parent| parent.selected_attachment_key.is_none()).map(|p| p.key.clone()).collect();
        let mut seen = BTreeSet::new();
        parents.retain(|parent| {
            (parent.selected_attachment_key.is_none() || !whole.contains(&parent.key))
                && seen.insert((parent.key.clone(), parent.selected_attachment_key.clone()))
        });
        Ok(parents)
    }

    async fn plan_target(
        &self,
        parent: &ResolvedParentItem,
        key: String,
        result: Result<ResolvedAttachmentMetadata, IndexingSourceError>,
    ) -> TargetRow {
        let mut row = TargetRow::new(parent.key.clone(), key);
        row.parent_title = parent.title().map(str::to_owned);
        let metadata = match result {
            Ok(metadata) if has_tag(&metadata.data, &self.exclude) => {
                row.status = TargetStatus::Excluded;
                return row;
            }
            Ok(metadata) => metadata,
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::IncompatibleAttachment {
                    ..
                },
            }) => {
                row.status = TargetStatus::Skipped;
                return row;
            }
            Err(_) => return row,
        };
        match self.inspect(&metadata).await {
            Ok((status, key, local_path)) => {
                row.attachment_title = metadata.title().map(str::to_owned);
                row.filename = Some(metadata.freshness.filename.clone());
                row.status = status;
                row.prepared = Some(Prepared {
                    parent: parent.clone(),
                    metadata,
                    key,
                    local_path,
                });
            }
            Err(error) => {
                tracing::warn!(attachment_key = %row.attachment_key, %error, "target inspection failed");
            }
        }
        row
    }

    /// The target's cache status and key, and the local PDF of a cache miss stored locally.
    async fn inspect(
        &self,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<(TargetStatus, CacheKey, Option<PathBuf>), ExtractError> {
        if metadata.freshness.library != self.source.library() {
            return Err(ExtractError::IdentityMismatch);
        }
        let md5 = metadata.freshness.md5.map(hex::encode);
        let key = CacheKey::derive(
            &metadata.freshness.attachment_key,
            md5.as_deref(),
            Some(self.config.tier.as_str()),
            self.config.ocr_mode.as_str(),
        );
        if self.cached(&key).await? {
            return Ok((TargetStatus::Cached, key, None));
        }
        // Resolution yields a local reference or a deferred Web descriptor;
        // it never opens the Web byte stream.
        let target = self.source.resolve_attachment_bytes(metadata).await?;
        if target.freshness != metadata.freshness {
            return Err(ExtractError::SourceChanged);
        }
        let (source, local_path) = match target.source {
            AttachmentSource::LocalStored {
                path,
            } => ("local-file", Some(path)),
            AttachmentSource::WebBinary => ("web-binary", None),
        };
        Ok((TargetStatus::NeedsExtraction(source), key, local_path))
    }

    /// Whether a valid cache entry exists. An invalid entry is a miss.
    async fn cached(&self, key: &CacheKey) -> Result<bool, ExtractError> {
        let cache = Arc::clone(&self.cache);
        let key = key.clone();
        tokio::task::spawn_blocking(move || cache.contains(&key))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))?
            .map_err(ExtractError::from)
    }

    /// The weights of `targets` (plan rows by id): pages of the cached result, else of the local
    /// PDF, else estimated from the file size. Reads files concurrently on the blocking executor.
    pub(crate) async fn weigh(
        &self,
        targets: &[(TargetId, &TargetRow)],
        progress: &dyn Progress,
    ) -> Vec<(TargetId, PageCount)> {
        let total = targets.len();
        let mut done = 0;
        progress.step(Step::CountingPages {
            done,
            total,
        });
        stream::iter(targets)
            .map(|(id, row)| async move { (*id, self.page_count(row).await) })
            .buffered(PLANNING_CONCURRENCY)
            .inspect(|_| {
                done += 1;
                progress.step(Step::CountingPages {
                    done,
                    total,
                });
            })
            .collect()
            .await
    }

    async fn page_count(&self, row: &TargetRow) -> PageCount {
        let bytes = row.byte_length;
        let Some(prepared) = &row.prepared else {
            return PageCount::estimate(bytes);
        };
        let count = if row.is_cached() {
            let cache = Arc::clone(&self.cache);
            let key = prepared.key.clone();
            tokio::task::spawn_blocking(move || {
                let pages =
                    cache.read_structured_content(&key).ok().and_then(|structured| pages::result_pages(&structured));
                pages.map_or_else(|| PageCount::estimate(bytes), PageCount::exact)
            })
            .await
        } else {
            let path = prepared.local_path.clone();
            tokio::task::spawn_blocking(move || PageCount::of_pdf(path.as_deref(), bytes)).await
        };
        count.unwrap_or_else(|_| PageCount::estimate(bytes))
    }

    /// Extracts every target that needs it, up to `[mineru].concurrency` at a time, reporting
    /// each terminal outcome's line to `progress` as soon as it is known. Outcomes of targets that
    /// need no extraction come first, the others in completion order.
    pub(crate) async fn execute(
        &self,
        plan: ExtractPlan,
        cancel: &CancellationToken,
        progress: &dyn Progress,
    ) -> Vec<TargetOutcome> {
        let mut outcomes = Vec::with_capacity(plan.rows.len());
        let mut to_extract = Vec::new();
        for (id, row) in plan.rows.iter().enumerate() {
            let outcome = match (row.status, &row.prepared) {
                (TargetStatus::NeedsExtraction(_), Some(_)) => {
                    to_extract.push((id, row));
                    continue;
                }
                (TargetStatus::Skipped, _) => {
                    TargetOutcome::new(row, OutcomeKind::Skipped, "not a compatible PDF attachment")
                }
                (TargetStatus::Excluded, _) => TargetOutcome::new(row, OutcomeKind::Skipped, "excluded"),
                (TargetStatus::Unavailable(reason), _) => TargetOutcome::new(row, OutcomeKind::Failed, reason),
                (TargetStatus::Cached, _) => TargetOutcome::new(row, OutcomeKind::Cached, "already extracted"),
                (TargetStatus::NeedsExtraction(_), None) => TargetOutcome::new(row, OutcomeKind::Failed, "unplanned"),
            };
            progress.row(&outcome.row());
            outcomes.push(outcome);
        }
        let weights: Vec<TargetWeight> = self
            .weigh(&to_extract, progress)
            .await
            .into_iter()
            .zip(&to_extract)
            .map(|((id, count), (_, row))| TargetWeight {
                id,
                pages: count.pages,
                estimated: count.estimated,
                bytes: row.byte_length,
                extract: true,
                enrich: false,
                embed: false,
            })
            .collect();
        progress.planned(&weights);
        pipeline::extraction_lane(
            to_extract.into_iter().zip(weights.iter().map(|weight| weight.pages)).collect(),
            self.config.concurrency,
            |((id, row), pages)| async move {
                let outcome = match &row.prepared {
                    _ if cancel.is_cancelled() => {
                        TargetOutcome::new(row, OutcomeKind::Failed, "cancelled before this target")
                    }
                    None => TargetOutcome::new(row, OutcomeKind::Failed, "unplanned"),
                    Some(prepared) => {
                        progress.started(id, &row.label());
                        let started = std::time::Instant::now();
                        match self.extract_one(id, prepared, pages, cancel, progress).await {
                            Ok(chunks) => TargetOutcome {
                                elapsed: Some(started.elapsed()),
                                ..TargetOutcome::new(row, OutcomeKind::Extracted, format!("{chunks} chunks"))
                            },
                            Err(error) => TargetOutcome::new(row, OutcomeKind::Failed, error.to_string()),
                        }
                    }
                };
                (id, outcome)
            },
            |(id, outcome): (TargetId, TargetOutcome)| {
                progress.finished(id, outcome.kind != OutcomeKind::Failed, Some(&outcome.row()));
                outcomes.push(outcome);
            },
        )
        .await;
        outcomes
    }

    /// Extracts one target and returns the number of chunks the result yields.
    async fn extract_one(
        &self,
        id: TargetId,
        prepared: &Prepared,
        pages: u32,
        cancel: &CancellationToken,
        progress: &dyn Progress,
    ) -> Result<usize, ExtractError> {
        let structured = self.extract_target(id, prepared, pages, cancel, progress).await?;
        progress.stage(id, Stage::Chunk);
        let chunking = self.chunking.clone();
        let count = tokio::task::spawn_blocking(move || {
            document::parse(&structured).map(|parsed| chunk_document(&parsed, &chunking).len())
        })
        .await
        .map_err(|error| ExtractError::Blocking(error.to_string()))??;
        match count {
            0 => Err(no_chunks(&self.config)),
            count => Ok(count),
        }
    }

    /// The extraction lane's work for one target of `pages` pages (as weighed, perhaps estimated):
    /// extracts it into the cache, reports its real page count and returns its
    /// `structured_content.json`.
    pub(crate) async fn extract_target(
        &self,
        id: TargetId,
        prepared: &Prepared,
        pages: u32,
        cancel: &CancellationToken,
        progress: &dyn Progress,
    ) -> Result<Vec<u8>, ExtractError> {
        progress.stage(id, Stage::Extract);
        let (structured, pages) =
            self.extract_to_cache(prepared, pages, cancel, &|event| progress.mineru(id, event)).await?;
        if let Some(pages) = pages {
            progress.pages(id, pages);
            progress.advance(id, Lane::Extract, u64::from(pages));
        }
        Ok(structured)
    }

    /// The target's cached `structured_content.json`.
    pub(crate) async fn read_cached(&self, prepared: &Prepared) -> Result<Vec<u8>, ExtractError> {
        let cache = Arc::clone(&self.cache);
        let key = prepared.key.clone();
        tokio::task::spawn_blocking(move || cache.read_structured_content(&key))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))?
            .map_err(ExtractError::from)
    }

    /// The images of the target's cached result, by ZIP member name.
    pub(crate) async fn read_cached_images(
        &self,
        prepared: &Prepared,
    ) -> Result<std::collections::BTreeMap<String, Vec<u8>>, ExtractError> {
        let cache = Arc::clone(&self.cache);
        let key = prepared.key.clone();
        tokio::task::spawn_blocking(move || cache.read_images(&key))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))?
            .map_err(ExtractError::from)
    }

    /// Downloads the PDF of `pages` pages, runs it through MinerU, validates the result, publishes
    /// it and returns its `structured_content.json` and page count. `report` hears its phases at
    /// MinerU.
    async fn extract_to_cache(
        &self,
        prepared: &Prepared,
        pages: u32,
        cancel: &CancellationToken,
        report: &(dyn Fn(MineruEvent) + Sync),
    ) -> Result<(Vec<u8>, Option<u32>), ExtractError> {
        let resolved = self.source.resolve_attachment_bytes(&prepared.metadata).await?;
        if resolved.freshness != prepared.metadata.freshness {
            return Err(ExtractError::SourceChanged);
        }
        let pdf = match &resolved.source {
            AttachmentSource::LocalStored {
                path,
            } => tokio::fs::read(path).await.map_err(|error| ExtractError::Bytes(error.to_string()))?.into(),
            AttachmentSource::WebBinary => {
                use futures::TryStreamExt;
                let stream = self.source.open_web_stream(&resolved).await.map_err(|outcome| {
                    IndexingSourceError::SourceUnavailable {
                        outcome,
                    }
                })?;
                let chunks: Vec<Bytes> =
                    stream.try_collect().await.map_err(|error| ExtractError::Bytes(error.to_string()))?;
                chunks.concat().into()
            }
        };
        let file_name = match prepared.metadata.freshness.filename.rsplit(['/', '\\']).next() {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => "document.pdf".to_owned(),
        };
        let zip = tokio::select! {
            result = self.client.extract(&file_name, pdf, pages, report) => result?,
            () = cancel.cancelled() => return Err(ExtractError::Cancelled),
        };
        let cache = Arc::clone(&self.cache);
        let key = prepared.key.clone();
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Option<u32>), ExtractError> {
            let structured = cache::read_structured_content(std::io::Cursor::new(&zip))?;
            let pages = pages::document_pages(&document::parse(&structured)?);
            cache.publish(&key, &zip)?;
            Ok((structured, pages))
        })
        .await
        .map_err(|error| ExtractError::Blocking(error.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_items_count_as_not_found() {
        let api = |status| {
            IndexingSourceError::Read(ReadError(ZoteroApiError::Api {
                status,
                message: String::new(),
            }))
        };
        assert!(is_not_found(&IndexingSourceError::ParentNotFound));
        assert!(is_not_found(&api(404)));
        assert!(!is_not_found(&api(500)));
        assert!(!is_not_found(&IndexingSourceError::Decode("x".into())));
    }

    #[test]
    fn outcome_rows_mark_their_change_on_one_line() {
        let mut row = TargetRow::new("PARENT01".into(), "ATTACH01".into());
        row.parent_title = Some("A\nTitle".into());
        assert_eq!(row.label(), "A Title [ATTACH01]");
        let outcome = TargetOutcome::new(&row, OutcomeKind::Failed, "boom\nbad");
        assert_eq!(outcome.row().to_string(), "! extract         A Title [ATTACH01] FAILED: boom bad");
        let extracted = TargetOutcome {
            elapsed: Some(std::time::Duration::from_millis(4800)),
            ..TargetOutcome::new(&row, OutcomeKind::Extracted, "76 chunks")
        };
        assert_eq!(extracted.row().to_string(), "+ extract         A Title [ATTACH01] 76 chunks (4.8s)");
        let cached =
            TargetOutcome::new(&TargetRow::new("PARENT01".into(), "ATTACH01".into()), OutcomeKind::Cached, "ok");
        assert_eq!(cached.row().to_string(), "= cached          (untitled) [ATTACH01]");
    }

    #[test]
    fn an_empty_extraction_error_names_the_tier_and_ocr_mode() {
        let config = MineruConfig {
            url: "http://127.0.0.1:8000".parse().expect("url"),
            api_key_env: None,
            tier: crate::semantic::mineru::MineruTier::Standard,
            ocr_mode: crate::semantic::mineru::MineruOcrMode::Txt,
            parse_timeout: crate::semantic::mineru::ParseTimeout {
                per_page: std::time::Duration::from_secs(1),
                minimum: std::time::Duration::from_secs(1),
            },
            poll_interval: std::time::Duration::from_millis(1),
            concurrency: 2,
        };
        let message = no_chunks(&config).to_string();
        assert!(message.contains("`standard`") && message.contains("`txt`"), "message: {message}");
    }
}
