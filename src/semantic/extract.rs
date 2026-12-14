//! Extraction stage: resolve selectors to PDF attachment targets, report each
//! target's cache status, and extract the ones without a valid cache entry.
//!
//! Extraction success is the presence of a valid cache entry; failures are
//! reported per target and nothing else is recorded. Rerunning converges.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::semantic::cache::{CacheError, ExtractionCacheKey, ZipArtifactCache};
use crate::semantic::extraction::ExtractionInput;
use crate::semantic::extraction::mineru::{
    MINERU_PARSER_SCHEMA_ID, MineruCliBackend, MineruCliConfig, MineruCliError, PINNED_MINERU_VERSION,
};
use crate::semantic::provider::ProviderId;
use crate::zotero::indexing::IndexingSource;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, ResolvedAttachmentMetadata, ResolvedParentItem, SourceOutcome,
};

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
    Extraction(#[from] MineruCliError),
    #[error("source metadata identity does not match the selected target")]
    IdentityMismatch,
    #[error(transparent)]
    Freshness(#[from] crate::zotero::indexing_source::FreshnessContractError),
    #[error("attachment changed after planning; retry")]
    SourceChanged,
    #[error("blocking operation failed: {0}")]
    Blocking(String),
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

    fn require_selection(&self) -> Result<(), ExtractError> {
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
    prepared: Option<Prepared>,
}

#[derive(Debug)]
struct Prepared {
    metadata: ResolvedAttachmentMetadata,
    key: ExtractionCacheKey,
}

impl TargetRow {
    fn new(parent_key: String, attachment_key: String) -> Self {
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
    cache: Arc<ZipArtifactCache>,
    backend: MineruCliBackend,
    config_digest: [u8; 32],
}

impl<S: IndexingSource> ExtractService<S> {
    pub(crate) fn new(source: S, cache_dir: PathBuf, config: MineruCliConfig) -> Result<Self, ExtractError> {
        let backend = MineruCliBackend::new(config);
        let config_digest = backend.config_digest(&backend.config().extra_args).map_err(CacheError::from)?;
        Ok(Self {
            source,
            cache: Arc::new(ZipArtifactCache::new(cache_dir)),
            backend,
            config_digest,
        })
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
                Err(_) => {
                    let mut row = TargetRow::new(String::new(), String::new());
                    row.selector = Some(item.clone());
                    row.status = TargetStatus::Unavailable("item_lookup_unavailable");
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
        row.parent_title = parent.payload.title.clone();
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
                row.attachment_title = metadata.payload.title.clone();
                row.filename = Some(metadata.freshness.filename.clone());
                row.byte_length = metadata.freshness.byte_length;
                row.status = status;
                row.prepared = Some(Prepared {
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

    async fn inspect(
        &self,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<(TargetStatus, ExtractionCacheKey), ExtractError> {
        if metadata.freshness.library != self.source.library() {
            return Err(ExtractError::IdentityMismatch);
        }
        let key = ExtractionCacheKey::derive(
            &metadata.freshness.canonical_bytes()?,
            ProviderId::Mineru,
            PINNED_MINERU_VERSION,
            &self.config_digest,
            MINERU_PARSER_SCHEMA_ID,
        )?;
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
    async fn cached(&self, key: &ExtractionCacheKey) -> Result<bool, ExtractError> {
        let cache = Arc::clone(&self.cache);
        let key = *key;
        let result = tokio::task::spawn_blocking(move || cache.contains(&key))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))?;
        match result {
            Ok(present) => Ok(present),
            Err(CacheError::Io(error)) => Err(CacheError::Io(error).into()),
            Err(error) => {
                tracing::warn!(cache_key = %key.hex(), %error, "cached extraction bundle cannot be reused");
                Ok(false)
            }
        }
    }

    /// Extracts every target that needs it, forwarding each terminal outcome
    /// to `on_outcome` as soon as it is known.
    pub(crate) async fn execute<F>(
        &self,
        plan: ExtractPlan,
        cancel: &CancellationToken,
        mut on_outcome: F,
    ) -> Vec<TargetOutcome>
    where
        F: FnMut(&TargetOutcome),
    {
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
                (TargetStatus::NeedsExtraction(_), Some(prepared)) => match self.extract_one(prepared, cancel).await {
                    Ok(()) => TargetOutcome::new(row, OutcomeKind::Extracted, "extraction cached"),
                    Err(error) => TargetOutcome::new(row, OutcomeKind::Failed, format!("extraction failed: {error}")),
                },
            };
            on_outcome(&outcome);
            outcomes.push(outcome);
        }
        outcomes
    }

    async fn extract_one(&self, prepared: &Prepared, cancel: &CancellationToken) -> Result<(), ExtractError> {
        let resolved = self.source.resolve_attachment_bytes(&prepared.metadata).await?;
        if resolved.freshness != prepared.metadata.freshness {
            return Err(ExtractError::SourceChanged);
        }
        let input = match &resolved.source {
            AttachmentSource::LocalStored {
                path,
            } => ExtractionInput::LocalPath(path.clone()),
            AttachmentSource::WebBinary {
                ..
            } => {
                use futures::TryStreamExt;
                let stream = self.source.open_web_stream(&resolved).await.map_err(|outcome| {
                    IndexingSourceError::SourceUnavailable {
                        outcome,
                    }
                })?;
                ExtractionInput::ByteStream {
                    filename: prepared.metadata.freshness.filename.clone(),
                    stream: Box::pin(
                        stream.map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>),
                    ),
                }
            }
        };
        let bundle = self.backend.extract_input_with_cancel(input, cancel).await?;
        let cache = Arc::clone(&self.cache);
        let key = prepared.key;
        tokio::task::spawn_blocking(move || cache.publish(&key, &bundle))
            .await
            .map_err(|error| ExtractError::Blocking(error.to_string()))??;
        Ok(())
    }
}
