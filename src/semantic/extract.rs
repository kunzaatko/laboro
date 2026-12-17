//! Extraction stage: resolve selectors to PDF attachment targets, report each
//! target's cache status, and extract the ones without a valid cache entry.
//!
//! Extraction success is the presence of a valid cache entry; failures are
//! reported per target and nothing else is recorded. Rerunning converges.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;

use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::semantic::cache::{self, CacheError, CacheKey, MineruCache};
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::{ChunkingConfig, chunk_document};
use crate::semantic::mineru::client::{MineruClient, MineruError};
use crate::semantic::mineru::document::{self, DocumentError};
use crate::semantic::progress::{Progress, Stage};
use crate::text::safe_text;
use crate::zotero::contracts::ReadError;
use crate::zotero::indexing::IndexingSource;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutcomeKind {
    Extracted,
    Cached,
    Skipped,
    Failed,
}

/// The terminal result of one target.
#[derive(Debug)]
pub(crate) struct TargetOutcome {
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) kind: OutcomeKind,
    pub(crate) message: String,
}

impl TargetOutcome {
    /// One progress line: no secrets and no local paths.
    pub(crate) fn line(&self) -> String {
        format!(
            "index: progress: {:?} {}/{}: {}",
            self.kind,
            self.parent_key,
            self.attachment_key,
            safe_text(&self.message)
        )
    }

    fn new(row: &TargetRow, kind: OutcomeKind, message: impl Into<String>) -> Self {
        Self {
            parent_key: row.parent_key.clone(),
            attachment_key: row.attachment_key.clone(),
            kind,
            message: message.into(),
        }
    }
}

pub(crate) struct ExtractService<S> {
    source: S,
    cache: Arc<MineruCache>,
    client: MineruClient,
    config: MineruConfig,
    chunking: ChunkingConfig,
}

impl<S: IndexingSource> ExtractService<S> {
    pub(crate) fn new(
        source: S,
        cache_dir: PathBuf,
        config: MineruConfig,
        chunking: ChunkingConfig,
        api_key: Option<secrecy::SecretString>,
    ) -> Result<Self, ExtractError> {
        Ok(Self {
            source,
            cache: Arc::new(MineruCache::new(cache_dir)),
            client: MineruClient::new(&config, api_key)?,
            config,
            chunking,
        })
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
    /// status. Never opens Web byte streams and never writes.
    pub(crate) async fn plan(&self, selectors: &SelectorUnion) -> Result<ExtractPlan, ExtractError> {
        selectors.require_selection()?;
        let mut rows = Vec::new();
        let parents = self.resolve_parents(selectors, &mut rows).await?;
        let mut seen = BTreeSet::new();
        for parent in parents {
            let metadata = match self.source.attachment_metadata(&parent).await {
                Ok(metadata) => metadata,
                Err(_) => {
                    rows.push(TargetRow::new(parent.key.clone(), String::new()));
                    continue;
                }
            };
            for resolution in metadata {
                if seen.insert((parent.key.clone(), resolution.key.clone())) {
                    rows.push(self.plan_target(&parent, resolution.key, resolution.result).await);
                }
            }
        }
        rows.sort_by(|left, right| {
            (&left.parent_key, &left.attachment_key, &left.selector).cmp(&(
                &right.parent_key,
                &right.attachment_key,
                &right.selector,
            ))
        });
        Ok(ExtractPlan {
            rows,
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
        for item in &selectors.items {
            let selector = ItemSelector::parse(item);
            if matches!(&selector, ItemSelector::ExactTitle(title) if title.normalized.is_empty()) {
                return Err(ExtractError::EmptyItemSelector);
            }
            match self.source.resolve_parent(&selector).await {
                Ok(parent) => parents.push(parent),
                Err(
                    error @ (IndexingSourceError::AmbiguousTitle {
                        ..
                    }
                    | IndexingSourceError::AmbiguousCollection {
                        ..
                    }
                    | IndexingSourceError::CollectionNotFound(_)),
                ) => return Err(error.into()),
                Err(error) => {
                    let mut row = TargetRow::new(String::new(), String::new());
                    row.selector = Some(item.clone());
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
            Ok((status, key)) => {
                row.attachment_title = metadata.title().map(str::to_owned);
                row.filename = Some(metadata.freshness.filename.clone());
                row.byte_length = metadata.freshness.byte_length;
                row.status = status;
                row.prepared = Some(Prepared {
                    parent: parent.clone(),
                    metadata,
                    key,
                });
            }
            Err(error) => {
                tracing::warn!(attachment_key = %row.attachment_key, %error, "target inspection failed");
            }
        }
        row
    }

    async fn inspect(&self, metadata: &ResolvedAttachmentMetadata) -> Result<(TargetStatus, CacheKey), ExtractError> {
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
            return Ok((TargetStatus::Cached, key));
        }
        // Resolution yields a local reference or a deferred Web descriptor;
        // it never opens the Web byte stream.
        let target = self.source.resolve_attachment_bytes(metadata).await?;
        if target.freshness != metadata.freshness {
            return Err(ExtractError::SourceChanged);
        }
        let source = match target.source {
            AttachmentSource::LocalStored {
                ..
            } => "local-file",
            AttachmentSource::WebBinary {
                ..
            } => "web-binary",
        };
        Ok((TargetStatus::NeedsExtraction(source), key))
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

    /// Extracts every target that needs it, reporting each terminal outcome's line to `progress`
    /// as soon as it is known.
    pub(crate) async fn execute(
        &self,
        plan: ExtractPlan,
        cancel: &CancellationToken,
        progress: &dyn Progress,
    ) -> Vec<TargetOutcome> {
        progress.planned(plan.rows.len());
        let mut outcomes = Vec::with_capacity(plan.rows.len());
        for row in &plan.rows {
            let outcome = match (row.status, &row.prepared) {
                (TargetStatus::Skipped, _) => {
                    TargetOutcome::new(row, OutcomeKind::Skipped, "not a compatible PDF attachment")
                }
                (TargetStatus::Unavailable(reason), _) => TargetOutcome::new(row, OutcomeKind::Failed, reason),
                (TargetStatus::Cached, _) => TargetOutcome::new(row, OutcomeKind::Cached, "valid extraction exists"),
                (TargetStatus::NeedsExtraction(_), None) => TargetOutcome::new(row, OutcomeKind::Failed, "unplanned"),
                (TargetStatus::NeedsExtraction(_), Some(_)) if cancel.is_cancelled() => {
                    TargetOutcome::new(row, OutcomeKind::Failed, "cancelled before this target")
                }
                (TargetStatus::NeedsExtraction(_), Some(prepared)) => {
                    progress.started(&row.label());
                    match self.extract_one(prepared, cancel, progress).await {
                        Ok(chunks) => TargetOutcome::new(
                            row,
                            OutcomeKind::Extracted,
                            format!("extraction cached ({chunks} chunks)"),
                        ),
                        Err(error) => {
                            TargetOutcome::new(row, OutcomeKind::Failed, format!("extraction failed: {error}"))
                        }
                    }
                }
            };
            progress.finished(Some(&outcome.line()));
            outcomes.push(outcome);
        }
        outcomes
    }

    /// Extracts one target and returns the number of chunks the result yields.
    async fn extract_one(
        &self,
        prepared: &Prepared,
        cancel: &CancellationToken,
        progress: &dyn Progress,
    ) -> Result<usize, ExtractError> {
        progress.stage(Stage::Extract);
        let structured = self.extract_to_cache(prepared, cancel).await?;
        progress.stage(Stage::Chunk);
        match chunk_document(&document::parse(&structured)?, &self.chunking).len() {
            0 => Err(no_chunks(&self.config)),
            count => Ok(count),
        }
    }

    /// The target's `structured_content.json`: read from the cache on a hit, otherwise
    /// extracted through MinerU and published first.
    pub(crate) async fn structured_content(
        &self,
        row: &TargetRow,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ExtractError> {
        let prepared = row.prepared.as_ref().ok_or(ExtractError::SourceChanged)?;
        if !row.is_cached() {
            return self.extract_to_cache(prepared, cancel).await;
        }
        let cache = Arc::clone(&self.cache);
        let key = prepared.key.clone();
        tokio::task::spawn_blocking(move || cache.read_structured_content(&key))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))?
            .map_err(ExtractError::from)
    }

    /// Downloads the PDF, runs it through MinerU, validates the result, publishes it and
    /// returns its `structured_content.json`.
    async fn extract_to_cache(&self, prepared: &Prepared, cancel: &CancellationToken) -> Result<Vec<u8>, ExtractError> {
        let resolved = self.source.resolve_attachment_bytes(&prepared.metadata).await?;
        if resolved.freshness != prepared.metadata.freshness {
            return Err(ExtractError::SourceChanged);
        }
        let pdf = match &resolved.source {
            AttachmentSource::LocalStored {
                path,
            } => tokio::fs::read(path).await.map_err(|error| ExtractError::Bytes(error.to_string()))?.into(),
            AttachmentSource::WebBinary {
                ..
            } => {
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
            result = self.client.extract(&file_name, pdf) => result?,
            () = cancel.cancelled() => return Err(ExtractError::Cancelled),
        };
        let cache = Arc::clone(&self.cache);
        let key = prepared.key.clone();
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ExtractError> {
            let structured = cache::read_structured_content(std::io::Cursor::new(&zip))?;
            document::parse(&structured)?;
            cache.publish(&key, &zip)?;
            Ok(structured)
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
    fn outcome_lines_keep_the_plain_format() {
        let mut row = TargetRow::new("PARENT01".into(), "ATTACH01".into());
        row.parent_title = Some("A\nTitle".into());
        assert_eq!(row.label(), "A Title [ATTACH01]");
        let outcome = TargetOutcome::new(&row, OutcomeKind::Failed, "extraction failed: boom\nbad");
        assert_eq!(outcome.line(), "index: progress: Failed PARENT01/ATTACH01: extraction failed: boom bad");
        let cached = TargetOutcome::new(&row, OutcomeKind::Cached, "valid extraction exists");
        assert_eq!(cached.line(), "index: progress: Cached PARENT01/ATTACH01: valid extraction exists");
    }

    #[test]
    fn an_empty_extraction_error_names_the_tier_and_ocr_mode() {
        let config = MineruConfig {
            url: "http://127.0.0.1:8000".parse().expect("url"),
            api_key_env: None,
            tier: crate::semantic::mineru::MineruTier::Standard,
            ocr_mode: crate::semantic::mineru::MineruOcrMode::Txt,
            timeout: std::time::Duration::from_secs(1),
            poll_interval: std::time::Duration::from_millis(1),
            concurrency: 2,
        };
        let message = no_chunks(&config).to_string();
        assert!(message.contains("`standard`") && message.contains("`txt`"), "message: {message}");
        assert!(message.contains("ocr_mode = \"auto\""), "message: {message}");
    }
}
