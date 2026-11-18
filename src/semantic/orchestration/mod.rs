//! Semantic indexing orchestration: pure plans over curated source observations,
//! read-only inspection, and extraction-only durable execution. Vector execution
//! remains outside this phase; no embedding or Qdrant client is constructed here.

mod jobs;
mod materialize;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::config::ResolvedStorage;
use crate::config::grammar::{BackendKind, EmbeddingRaw, VectorBindingRaw};
use crate::semantic::cache::ExtractionCacheKey;
use crate::semantic::extraction::mineru::{MINERU_PARSER_SCHEMA_ID, derive_document_identity};
use crate::semantic::extraction::mineru::{MineruCliBackend, MineruCliConfig, MineruCliError, PINNED_MINERU_VERSION};
use crate::semantic::extraction::{ExtractionInput, ProviderArtifactBundle};
use crate::semantic::payload::{PayloadError, PayloadPartProvider, compose_payload};
use crate::semantic::planning::{
    AggregateStatus, CollectionSelection, PlanContractError, ReasonCode, SelectorUnion, TargetOutcome,
    TargetOutcomeKind, canonical_json,
};
use crate::semantic::provider::ProviderId;
use crate::semantic::state::{
    CollectionTargetStatus, ExtractionStatus, ExtractionSuccess, ScopeIdentity, SqliteIndexState, StateError,
    TargetIdentity, TargetObservation, TargetRecord,
};
use crate::semantic::storage::{ArtifactSink, StorageError, StorageRoutes};
use crate::zotero::indexing::IndexingSource;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{
    AttachmentFreshnessIdentity, AttachmentSource, ItemSelector, LibraryIdentity, ResolvedAttachmentMetadata,
    ResolvedParentItem, SourceOutcome,
};

#[derive(Debug, Error)]
pub(crate) enum IndexError {
    #[error(transparent)]
    Source(#[from] IndexingSourceError),
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Payload(#[from] PayloadError),
    #[error(transparent)]
    Plan(#[from] PlanContractError),
    #[error(transparent)]
    Extraction(#[from] MineruCliError),
    #[error(transparent)]
    Parser(#[from] crate::semantic::extraction::mineru::MineruParseError),
    #[error(transparent)]
    Materialization(#[from] crate::semantic::extraction::mineru::MineruMaterializationError),
    #[error(transparent)]
    Freshness(#[from] crate::zotero::indexing_source::FreshnessContractError),
    #[error(transparent)]
    Identity(#[from] crate::semantic::extraction::LengthPrefixError),
    #[error("blocking indexing operation failed: {0}")]
    Blocking(String),
    #[error("invalid indexing configuration: {0}")]
    Configuration(String),
    #[error("vector execution is not available in this phase; use --dry-run to inspect the plan")]
    VectorExecutionUnavailable,
    #[error("attachment freshness changed after planning; retry with a fresh plan")]
    SourceChanged,
    #[error("vector executor failed ({category}): {message}")]
    VectorDispatch {
        retryable: bool,
        category: &'static str,
        message: String,
    },
}

// TODO: This would be more ergonomic down the line potentially if the enums held some values that
// are then used down in the pipeline. Same for Action and VectorAction potentially. <04-11-2026>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Workflow {
    Extract,
    Add,
    Sync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Extract,
    Reuse,
    RebuildChunks,
    ReplacePayload,
    Unchanged,
    Remove,
    Blocked,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VectorAction {
    Add,
    Update,
    Remove,
    Unchanged,
    UnknownAfterExtraction,
}

#[derive(Debug, Clone)]
pub(crate) struct VectorWork {
    pub(crate) name: String,
    pub(crate) action: VectorAction,
    pub(crate) count: Option<usize>,
}

/// Safe source facts, not CLI-formatted text or a complete payload snapshot.
#[derive(Debug, Clone)]
pub(crate) struct PlanRow {
    pub(crate) library: LibraryIdentity,
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    /// Present only when an item selector could not be resolved into a target.
    pub(crate) selector: Option<String>,
    pub(crate) parent_title: Option<String>,
    pub(crate) attachment_title: Option<String>,
    pub(crate) logical_collection: Option<String>,
    pub(crate) action: Action,
    pub(crate) source_kind: &'static str,
    pub(crate) filename: Option<String>,
    pub(crate) byte_length: Option<u64>,
    pub(crate) chunk_count: Option<usize>,
    pub(crate) point_deletions: Option<usize>,
    pub(crate) vectors: Vec<VectorWork>,
    pub(crate) reason: &'static str,
}

impl PlanRow {
    fn for_target(
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
        key: String,
        collection: Option<&CollectionSelection>,
    ) -> Self {
        let mut row = Self::for_identity(library, parent.key.clone(), key, collection);
        row.parent_title = parent.payload.title.clone();
        row
    }
    fn for_identity(
        library: LibraryIdentity,
        parent_key: String,
        attachment_key: String,
        collection: Option<&CollectionSelection>,
    ) -> Self {
        Self {
            library,
            parent_key,
            attachment_key,
            selector: None,
            parent_title: None,
            attachment_title: None,
            logical_collection: collection.map(|selection| selection.logical_key.clone()),
            action: Action::Blocked,
            source_kind: "metadata",
            filename: None,
            byte_length: None,
            chunk_count: None,
            point_deletions: None,
            vectors: Vec::new(),
            reason: "target_unavailable",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct VectorInput {
    pub(crate) path: String,
    pub(crate) profile: String,
    pub(crate) profile_digest: [u8; 32],
    pub(crate) required: bool,
}

// FIX: This should be the responsibility of the implementers of the embedding providers in the code. <04-11-2026>
/// Static profile identity calculation never resolves credential references or
/// initializes embedding models. Operational timeout/batch/retry settings do
/// not change embedding semantics and are excluded.
pub(crate) fn vector_inputs(
    bindings: &BTreeMap<String, VectorBindingRaw>,
    embedding: &EmbeddingRaw,
) -> Result<BTreeMap<String, VectorInput>, IndexError> {
    bindings.iter().map(|(name,binding)| {
        let descriptor=if let Some(profile)=embedding.dense.get(&binding.embedding) {
            let backend=if profile.backend=="fastembed" {
                serde_json::json!({"kind":"fastembed","implementation":"6.0.2"})
            } else {
                let backend=embedding.backends.get(&profile.backend).ok_or_else(||IndexError::Configuration("embedding backend is not configured".into()))?;
                let kind=match backend.kind {BackendKind::OpenAiCompatible=>"openai_compatible",BackendKind::AzureOpenAi=>"azure_openai"};
                serde_json::json!({"kind":kind,"base_url":backend.base_url,"endpoint":backend.endpoint,"deployment":backend.deployment,"api_version":backend.api_version})
            };
            serde_json::json!({"kind":"dense","model":profile.model,"dimension":profile.dimension,"backend":backend})
        } else if let Some(profile)=embedding.sparse.get(&binding.embedding) {
            serde_json::json!({"kind":"sparse","model":profile.model,"implementation":"fastembed/6.0.2"})
        } else {return Err(IndexError::Configuration("embedding profile is not configured".into()));};
        let mut digest=Sha256::new();
        digest.update(b"zotero-mcp.embedding-profile.v1\0");
        digest.update(canonical_json(&descriptor)?.as_bytes());
        Ok((name.clone(),VectorInput{path:binding.input.clone(),profile:binding.embedding.clone(),profile_digest:digest.finalize().into(),required:binding.required}))
    }).collect()
}

#[derive(Debug)]
struct PreparedTarget {
    parent: Arc<ResolvedParentItem>,
    metadata: ResolvedAttachmentMetadata,
    key: ExtractionCacheKey,
    document_id: String,
    payload_digest: [u8; 32],
    unchanged: bool,
}

#[derive(Debug)]
pub(crate) struct IndexPlan {
    pub(crate) workflow: Workflow,
    pub(crate) collection: Option<CollectionSelection>,
    pub(crate) rows: Vec<PlanRow>,
    pub(crate) warnings: Vec<String>,
    prepared: Vec<PreparedTarget>,
    blocked: Vec<TargetOutcome>,
    /// Source-authoritative removal evidence, separate from mutable UI rows.
    confirmed_removals: BTreeSet<(String, String)>,
}

impl IndexPlan {
    /// True only when this invocation has changes requiring the deferred
    /// vector runtime. Empty, skipped, unchanged and blocked-only selections
    /// do not become fabricated vector work.
    pub(crate) fn requires_vector_execution(&self) -> bool {
        self.rows.iter().any(|row| {
            matches!(
                row.action,
                Action::Extract | Action::Reuse | Action::RebuildChunks | Action::ReplacePayload | Action::Remove
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn rendering_fixture(
        workflow: Workflow,
        collection: Option<CollectionSelection>,
        rows: Vec<PlanRow>,
    ) -> Self {
        Self {
            workflow,
            collection,
            rows,
            warnings: Vec::new(),
            prepared: Vec::new(),
            blocked: Vec::new(),
            confirmed_removals: BTreeSet::new(),
        }
    }
    pub(crate) fn status(&self) -> AggregateStatus {
        let failures = self.rows.iter().filter(|row| row.action == Action::Blocked).count();
        let successes = self.rows.iter().filter(|row| !matches!(row.action, Action::Blocked | Action::Skipped)).count();
        if failures > 0 {
            if successes > 0 {
                AggregateStatus::Partial
            } else {
                AggregateStatus::Failed
            }
        } else if self.rows.iter().all(|row| matches!(row.action, Action::Unchanged | Action::Skipped)) {
            AggregateStatus::NoWork
        } else {
            AggregateStatus::Complete
        }
    }
}

/// Ledger-first inspection used before constructing even a Zotero runtime.
pub(crate) async fn has_tracked_scopes(
    path: &Path,
    library: LibraryIdentity,
    collection: Option<&str>,
) -> Result<bool, IndexError> {
    let Some(state) = SqliteIndexState::open_readonly(path).await? else {
        return Ok(false);
    };
    Ok(!state.tracked_scopes(library, collection).await?.is_empty())
}

#[derive(Debug)]
pub(crate) struct IndexService<S> {
    source: S,
    storage: ResolvedStorage,
    backend: MineruCliBackend,
    processing: String,
    config_digest: [u8; 32],
}

impl<S: IndexingSource> IndexService<S> {
    pub(crate) fn new(source: S, storage: ResolvedStorage, config: MineruCliConfig) -> Result<Self, IndexError> {
        let backend = MineruCliBackend::new(config);
        let processing = backend.processing_identity(&backend.config().extra_args)?;
        let config_digest = backend.config_digest(&backend.config().extra_args)?;
        Ok(Self {
            source,
            storage,
            backend,
            processing,
            config_digest,
        })
    }

    pub(crate) async fn plan(
        &self,
        workflow: Workflow,
        selectors: &SelectorUnion,
        collection: Option<CollectionSelection>,
        vectors: &BTreeMap<String, VectorInput>,
    ) -> Result<IndexPlan, IndexError> {
        if workflow != Workflow::Sync {
            selectors.clone().require_explicit_selection()?;
        }
        if workflow != Workflow::Extract && collection.is_none() {
            // TODO: The workflow enum attached inner types would prevent exactly the need of checking this... <04-11-2026>
            return Err(IndexError::Configuration("logical collection is required".into()));
        }
        let state = SqliteIndexState::open_readonly(&self.storage.state_path).await?;
        let tracked = if workflow == Workflow::Sync {
            match &state {
                Some(state) => {
                    state
                        .tracked_scopes(
                            self.source.library(),
                            collection.as_ref().map(|value| value.logical_key.as_str()),
                        )
                        .await?
                }
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let mut plan = IndexPlan {
            workflow,
            collection,
            rows: Vec::new(),
            warnings: Vec::new(),
            prepared: Vec::new(),
            blocked: Vec::new(),
            confirmed_removals: BTreeSet::new(),
        };
        if workflow == Workflow::Sync && tracked.is_empty() {
            plan.warnings.push("No tracked targets in the selected collection.".into());
            return Ok(plan);
        }
        let parents = if workflow == Workflow::Sync
            && (selectors.all || (selectors.items.is_empty() && selectors.collections.is_empty()))
        {
            let keys: BTreeSet<_> = tracked.iter().map(|scope| scope.target.parent_key.clone()).collect();
            let mut parents = Vec::new();
            for key in keys {
                match self.source.resolve_parent(&ItemSelector::Key(key.clone())).await {
                    Ok(parent) => parents.push(parent),
                    Err(error) => {
                        for scope in tracked.iter().filter(|scope| scope.target.parent_key == key) {
                            self.source_failure(
                                &mut plan,
                                scope.target.parent_key.clone(),
                                scope.target.attachment_key.clone(),
                                &error,
                                state.as_ref(),
                            )
                            .await;
                        }
                    }
                }
            }
            parents
        } else {
            self.resolve_parents(selectors, &mut plan, &tracked, state.as_ref()).await?
        };
        let allowed: BTreeSet<_> = tracked
            .iter()
            .map(|scope| (scope.target.parent_key.clone(), scope.target.attachment_key.clone()))
            .collect();
        let mut seen = BTreeSet::new();
        for parent in parents {
            let parent = Arc::new(parent);
            let metadata = match self.source.attachment_metadata(&parent).await {
                Ok(metadata) => metadata,
                Err(error) => {
                    if workflow == Workflow::Sync {
                        for scope in tracked.iter().filter(|scope| scope.target.parent_key == parent.key) {
                            self.source_failure(
                                &mut plan,
                                scope.target.parent_key.clone(),
                                scope.target.attachment_key.clone(),
                                &error,
                                state.as_ref(),
                            )
                            .await;
                        }
                    } else {
                        self.source_failure(&mut plan, parent.key.clone(), String::new(), &error, state.as_ref()).await;
                    }
                    continue;
                }
            };
            for resolution in metadata {
                let pair = (parent.key.clone(), resolution.key.clone());
                if (workflow == Workflow::Sync && !allowed.contains(&pair)) || !seen.insert(pair) {
                    continue;
                }
                self.plan_target(
                    &mut plan,
                    state.as_ref(),
                    Arc::clone(&parent),
                    resolution.key,
                    resolution.result,
                    vectors,
                )
                .await;
            }
            // Absence from /children is not removal evidence. Re-read missing
            // tracked children with a pin to obtain a fresh independent outcome.
            if workflow == Workflow::Sync {
                for scope in tracked.iter().filter(|scope| scope.target.parent_key == parent.key) {
                    let pair = (parent.key.clone(), scope.target.attachment_key.clone());
                    if seen.contains(&pair) {
                        continue;
                    }
                    if parent.selected_attachment_key.as_ref().is_some_and(|pin| pin != &scope.target.attachment_key) {
                        continue;
                    }
                    let mut pinned = (*parent).clone();
                    pinned.selected_attachment_key = Some(scope.target.attachment_key.clone());
                    let metadata = match self.source.attachment_metadata(&pinned).await {
                        Ok(metadata) => metadata,
                        Err(error) => {
                            self.source_failure(
                                &mut plan,
                                scope.target.parent_key.clone(),
                                scope.target.attachment_key.clone(),
                                &error,
                                state.as_ref(),
                            )
                            .await;
                            continue;
                        }
                    };
                    for resolution in metadata {
                        if resolution.key != scope.target.attachment_key
                            || !seen.insert((parent.key.clone(), resolution.key.clone()))
                        {
                            continue;
                        }
                        self.plan_target(
                            &mut plan,
                            state.as_ref(),
                            Arc::clone(&parent),
                            resolution.key,
                            resolution.result,
                            vectors,
                        )
                        .await;
                    }
                }
            }
        }
        plan.rows.sort_by(|left, right| {
            left.parent_key
                .cmp(&right.parent_key)
                .then_with(|| left.attachment_key.cmp(&right.attachment_key))
                .then_with(|| left.selector.cmp(&right.selector))
        });
        if plan.rows.is_empty() || plan.rows.iter().all(|row| row.action == Action::Skipped) {
            plan.warnings.push("The selected scope contains no compatible tracked targets.".into());
        }
        Ok(plan)
    }

    async fn resolve_parents(
        &self,
        selectors: &SelectorUnion,
        plan: &mut IndexPlan,
        tracked: &[ScopeIdentity],
        state: Option<&SqliteIndexState>,
    ) -> Result<Vec<ResolvedParentItem>, IndexError> {
        if selectors.all {
            return Ok(self.source.all_parents().await?);
        }
        let mut parents = Vec::new();
        for name in &selectors.collections {
            parents.extend(self.source.collection_parents(name).await?);
        }
        for item in &selectors.items {
            let selector = ItemSelector::parse(item);
            if matches!(&selector,ItemSelector::ExactTitle(title) if title.normalized.is_empty()) {
                return Err(IndexError::Configuration("item selector must not be empty".into()));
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
                    let matching: Vec<_> = if let ItemSelector::Key(key) = &selector {
                        tracked
                            .iter()
                            .filter(|scope| &scope.target.parent_key == key || &scope.target.attachment_key == key)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if plan.workflow == Workflow::Sync && !matching.is_empty() {
                        for scope in matching {
                            self.source_failure(
                                plan,
                                scope.target.parent_key.clone(),
                                scope.target.attachment_key.clone(),
                                &error,
                                state,
                            )
                            .await;
                        }
                    } else {
                        let mut row = PlanRow::for_identity(
                            self.source.library(),
                            String::new(),
                            String::new(),
                            plan.collection.as_ref(),
                        );
                        row.selector = Some(item.clone());
                        row.reason = "item_lookup_unavailable";
                        plan.blocked.push(outcome_for(
                            &row,
                            TargetOutcomeKind::RetryableFailed,
                            ReasonCode::TARGET_UNAVAILABLE,
                            "Requested item lookup failed; other selectors continue.",
                        ));
                        plan.rows.push(row);
                    }
                }
            }
        }
        // A whole parent selection dominates pins; different attachment pins
        // otherwise remain distinct until final attachment-target deduplication.
        let all: BTreeSet<_> = parents
            .iter()
            .filter(|parent| parent.selected_attachment_key.is_none())
            .map(|parent| parent.key.clone())
            .collect();
        let mut seen = BTreeSet::new();
        parents.retain(|parent| {
            (!parent.selected_attachment_key.is_some() || !all.contains(&parent.key))
                && seen.insert((parent.key.clone(), parent.selected_attachment_key.clone()))
        });
        Ok(parents)
    }

    async fn source_failure(
        &self,
        plan: &mut IndexPlan,
        parent: String,
        attachment: String,
        error: &IndexingSourceError,
        state: Option<&SqliteIndexState>,
    ) {
        let mut row = PlanRow::for_identity(self.source.library(), parent, attachment, plan.collection.as_ref());
        if plan.workflow == Workflow::Sync
            && matches!(error,IndexingSourceError::SourceUnavailable{outcome} if outcome.confirms_removal())
        {
            row.action = Action::Remove;
            row.reason = "confirmed_removed";
            if self.removal_work(&mut row, state).await.is_err() {
                row.action = Action::Blocked;
                row.reason = "prior_memberships_unavailable";
                plan.blocked.push(outcome_for(
                    &row,
                    TargetOutcomeKind::RetryableFailed,
                    ReasonCode::TARGET_UNAVAILABLE,
                    "Prior memberships could not be inspected; removal is blocked.",
                ));
            } else {
                plan.confirmed_removals.insert((row.parent_key.clone(), row.attachment_key.clone()));
            }
        } else {
            plan.blocked.push(outcome_for(
                &row,
                TargetOutcomeKind::RetryableFailed,
                ReasonCode::TARGET_UNAVAILABLE,
                "Source lookup failed; previous state is preserved.",
            ));
        }
        plan.rows.push(row);
    }

    async fn removal_work(&self, row: &mut PlanRow, state: Option<&SqliteIndexState>) -> Result<(), IndexError> {
        let state = state.ok_or_else(|| IndexError::Configuration("removal requires retained memberships".into()))?;
        let target = TargetIdentity::new(row.library, row.parent_key.clone(), row.attachment_key.clone())
            .map_err(StateError::from)?;
        let scope = ScopeIdentity::new(
            target,
            row.logical_collection
                .clone()
                .ok_or_else(|| IndexError::Configuration("removal collection missing".into()))?,
        )
        .map_err(StateError::from)?;
        let memberships = state.memberships(&scope).await?;
        let points: BTreeSet<_> = memberships.iter().map(|member| member.point_uuid).collect();
        let mut vectors: BTreeMap<String, usize> = BTreeMap::new();
        for member in memberships {
            *vectors.entry(member.vector_name).or_default() += 1;
        }
        row.point_deletions = Some(points.len());
        row.vectors = vectors
            .into_iter()
            .map(|(name, count)| VectorWork {
                name,
                action: VectorAction::Remove,
                count: Some(count),
            })
            .collect();
        Ok(())
    }

    async fn plan_target(
        &self,
        plan: &mut IndexPlan,
        state: Option<&SqliteIndexState>,
        parent: Arc<ResolvedParentItem>,
        key: String,
        result: Result<ResolvedAttachmentMetadata, IndexingSourceError>,
        vectors: &BTreeMap<String, VectorInput>,
    ) {
        let fallback = PlanRow::for_target(self.source.library(), &parent, key.clone(), plan.collection.as_ref());
        if let Err(error) = self.plan_one(plan, state, parent, key, result, vectors).await {
            plan.blocked.push(outcome_for(
                &fallback,
                failure_kind(&error),
                ReasonCode::TARGET_UNAVAILABLE,
                "Target planning is blocked; other targets continue.",
            ));
            plan.rows.push(fallback);
        }
    }

    async fn plan_one(
        &self,
        plan: &mut IndexPlan,
        state: Option<&SqliteIndexState>,
        parent: Arc<ResolvedParentItem>,
        key: String,
        result: Result<ResolvedAttachmentMetadata, IndexingSourceError>,
        vectors: &BTreeMap<String, VectorInput>,
    ) -> Result<(), IndexError> {
        let identity =
            TargetIdentity::new(self.source.library(), parent.key.clone(), key.clone()).map_err(StateError::from)?;
        let prior = match state {
            Some(state) => state.target(&identity).await?,
            None => None,
        };
        let mut row = PlanRow::for_target(self.source.library(), &parent, key.clone(), plan.collection.as_ref());
        let metadata = match result {
            Ok(metadata) => metadata,
            Err(error) => {
                let outcome = match &error {
                    IndexingSourceError::SourceUnavailable {
                        outcome,
                    } => Some(outcome),
                    _ => None,
                };
                let removed = outcome.is_some_and(SourceOutcome::confirms_removal);
                if removed && prior.is_some() && plan.workflow == Workflow::Sync {
                    row.action = Action::Remove;
                    row.reason = "confirmed_removed";
                    self.removal_work(&mut row, state).await?;
                    plan.confirmed_removals.insert((row.parent_key.clone(), row.attachment_key.clone()));
                } else if matches!(
                    outcome,
                    Some(
                        SourceOutcome::IncompatibleAttachment { .. }
                            | SourceOutcome::ConfirmedIncompatibleAttachment { .. }
                    )
                ) && !(prior.is_some() && plan.workflow == Workflow::Sync)
                {
                    row.action = Action::Skipped;
                    row.reason = "incompatible_attachment";
                } else {
                    plan.blocked.push(outcome_for(
                        &row,
                        TargetOutcomeKind::RetryableFailed,
                        ReasonCode::TARGET_UNAVAILABLE,
                        "Source metadata is unavailable.",
                    ));
                }
                plan.rows.push(row);
                return Ok(());
            }
        };
        if metadata.freshness.library != self.source.library()
            || metadata.parent_key != parent.key
            || metadata.key != key
            || metadata.freshness.attachment_key != key
        {
            return Err(IndexError::Configuration(
                "source metadata identity does not match the selected target".into(),
            ));
        }
        row.attachment_title = metadata.payload.title.clone();
        row.filename = Some(metadata.freshness.filename.clone());
        row.byte_length = metadata.freshness.byte_length;
        let digest = metadata_digest(&parent, &metadata)?;
        let key = ExtractionCacheKey::derive(
            &metadata.freshness.canonical_bytes()?,
            ProviderId::Mineru,
            PINNED_MINERU_VERSION,
            &self.config_digest,
            MINERU_PARSER_SCHEMA_ID,
        )?;
        let identity_matches = extraction_matches(prior.as_ref(), &metadata.freshness, &self.processing)?;
        let document_id = if identity_matches {
            prior
                .as_ref()
                .and_then(|record| record.provider_document_identity.clone())
                .unwrap_or(derive_document_identity(&metadata.freshness.canonical_bytes()?, &self.processing)?)
        } else {
            derive_document_identity(&metadata.freshness.canonical_bytes()?, &self.processing)?
        };
        match self.cached(&key).await {
            Ok(Some(bundle)) => {
                row.source_kind = "cache";
                let unchanged = identity_matches
                    && prior.as_ref().is_some_and(|record| {
                        record.extraction_status == ExtractionStatus::Current
                            && record.indexed_payload_digest == Some(digest)
                    });
                if plan.workflow == Workflow::Extract {
                    row.action = if unchanged {
                        Action::Unchanged
                    } else {
                        Action::Reuse
                    };
                    row.reason = if unchanged {
                        "unchanged"
                    } else {
                        "validated_extraction_reuse"
                    };
                } else {
                    let scope = ScopeIdentity::new(
                        identity,
                        plan.collection
                            .as_ref()
                            .ok_or_else(|| IndexError::Configuration("collection missing".into()))?
                            .logical_key
                            .clone(),
                    )
                    .map_err(StateError::from)?;
                    let scope_record = match state {
                        Some(state) => state.collection_target(&scope).await?,
                        None => None,
                    };
                    let memberships = match state {
                        Some(state) => state.memberships(&scope).await?,
                        None => Vec::new(),
                    };
                    let parse_parent = Arc::clone(&parent);
                    let parse_metadata = metadata.clone();
                    let parse_id = document_id.clone();
                    let processing = self.processing.clone();
                    let inputs = vectors.clone();
                    let summary = tokio::task::spawn_blocking(move || {
                        materialize::summarize(
                            bundle,
                            &parse_parent,
                            &parse_metadata,
                            &parse_id,
                            &processing,
                            &inputs,
                            &memberships,
                        )
                    })
                    .await
                    .map_err(|error| IndexError::Blocking(error.to_string()))??;
                    row.chunk_count = Some(summary.chunk_count);
                    row.vectors = summary.vectors;
                    let vectors_unchanged = row.vectors.iter().all(|work| work.action == VectorAction::Unchanged);
                    let scope_current = scope_record.as_ref().is_some_and(|record| {
                        record.status == CollectionTargetStatus::Current
                            && record.applied_generation > 0
                            && record.provider_payload_version
                                == Some(u64::from(
                                    crate::semantic::extraction::mineru::MINERU_CHUNK_PAYLOAD_VERSION.get(),
                                ))
                    });
                    let chunker_matches = prior.as_ref().and_then(|record| record.chunk_materialization_identity.as_deref())
                            == Some(summary.chunker_identity.as_str())
                        // Point UUIDs bind the chunker/configuration. An exact
                        // applied membership/input/profile match is sufficient
                        // when an extract-only target has no chunk checkpoint.
                        || (identity_matches && scope_current && vectors_unchanged);
                    row.action = if summary.desired_point_count == 0 && row.vectors.is_empty() {
                        Action::Skipped
                    } else if !chunker_matches {
                        Action::RebuildChunks
                    } else if !unchanged || !scope_current || !vectors_unchanged {
                        Action::ReplacePayload
                    } else {
                        Action::Unchanged
                    };
                    row.reason = match row.action {
                        Action::Skipped => "no_vector_input",
                        Action::RebuildChunks => "deterministic_rematerialization",
                        Action::ReplacePayload => "payload_or_vector_changed",
                        _ => "unchanged",
                    };
                }
                plan.prepared.push(PreparedTarget {
                    parent,
                    metadata,
                    key,
                    document_id,
                    payload_digest: digest,
                    unchanged,
                });
            }
            Ok(None)
            | Err(IndexError::Storage(
                StorageError::InvalidEntry(_) | StorageError::Zip(_) | StorageError::UnsafeArtifactName(_),
            )) => {
                // Resolution produces a local reference or a deferred stored
                // binary descriptor; this never opens the Web byte stream.
                match self.source.resolve_attachment_bytes(&metadata).await {
                    Ok(target) if target.freshness == metadata.freshness => {
                        row.action = Action::Extract;
                        row.reason = "extraction_required";
                        row.source_kind = match target.source {
                            AttachmentSource::LocalStored {
                                ..
                            } => "local-file",
                            AttachmentSource::WebBinary {
                                ..
                            } => "web-binary",
                        };
                        row.vectors = vectors
                            .keys()
                            .map(|name| VectorWork {
                                name: name.clone(),
                                action: VectorAction::UnknownAfterExtraction,
                                count: None,
                            })
                            .collect();
                        plan.prepared.push(PreparedTarget {
                            parent,
                            metadata,
                            key,
                            document_id,
                            payload_digest: digest,
                            unchanged: false,
                        });
                    }
                    _ => {
                        plan.blocked.push(outcome_for(
                            &row,
                            TargetOutcomeKind::RetryableFailed,
                            ReasonCode::TARGET_UNAVAILABLE,
                            "Source bytes are unavailable or changed; previous state is preserved.",
                        ));
                    }
                }
            }
            Err(_) => {
                row.reason = "cache_temporarily_unavailable";
                plan.blocked.push(outcome_for(
                    &row,
                    TargetOutcomeKind::RetryableFailed,
                    ReasonCode::TARGET_UNAVAILABLE,
                    "Cache inspection is unavailable; previous state is preserved.",
                ));
            }
        }
        plan.rows.push(row);
        Ok(())
    }

    async fn cached(&self, key: &ExtractionCacheKey) -> Result<Option<Box<dyn ProviderArtifactBundle>>, IndexError> {
        let dir = self.storage.cache_dir.clone();
        let key = *key;
        let identity = self.processing.clone();
        tokio::task::spawn_blocking(move || {
            let mut routes = StorageRoutes::default();
            routes.register(ProviderId::Mineru, Box::new(crate::semantic::extraction::mineru::MineruRehydrator));
            let sink = ArtifactSink::Zip {
                dir,
                key,
            };
            match routes.retrieve_bundle(ProviderId::Mineru, &identity, &sink) {
                Ok(bundle) => Ok(Some(bundle)),
                Err(StorageError::Rehydrate(_, _)) => Ok(None),
                Err(error) => Err(IndexError::Storage(error)),
            }
        })
        .await
        .map_err(|error| IndexError::Blocking(error.to_string()))?
    }

    pub(crate) async fn execute_extract(
        &self,
        plan: IndexPlan,
        cancel: &CancellationToken,
    ) -> Result<Vec<TargetOutcome>, IndexError> {
        if plan.workflow != Workflow::Extract {
            return Err(IndexError::VectorExecutionUnavailable);
        }
        let mut outcomes = plan.blocked;
        outcomes.extend(plan.rows.iter().filter(|row| row.action == Action::Skipped).map(|row| {
            outcome_for(
                row,
                TargetOutcomeKind::Skipped,
                ReasonCode::INCOMPATIBLE_ATTACHMENT,
                "Attachment is not a compatible extraction target.",
            )
        }));
        if plan.prepared.is_empty() {
            return Ok(outcomes);
        }
        let mut writable = None;
        for target in plan.prepared {
            let row = plan
                .rows
                .iter()
                .find(|row| row.parent_key == target.metadata.parent_key && row.attachment_key == target.metadata.key)
                .ok_or_else(|| IndexError::Configuration("planned target is missing".into()))?;
            if cancel.is_cancelled() {
                outcomes.push(outcome_for(
                    row,
                    TargetOutcomeKind::RetryableFailed,
                    ReasonCode::EXTRACTION_FAILED,
                    "Indexing was cancelled before this target; previous state is preserved.",
                ));
                continue;
            }
            if target.unchanged && matches!(self.cached(&target.key).await, Ok(Some(_))) {
                outcomes.push(outcome_for(
                    row,
                    TargetOutcomeKind::Unchanged,
                    ReasonCode::UNCHANGED,
                    "Validated extraction is unchanged.",
                ));
                continue;
            }
            if writable.is_none() {
                writable = Some(SqliteIndexState::open(&self.storage.state_path).await?);
            }
            let state = writable.as_ref().ok_or_else(|| IndexError::Configuration("ledger was not opened".into()))?;
            let observation = observation(&target, self.source.library())?;
            if state.record_target_observation(&observation).await.is_err() {
                outcomes.push(outcome_for(
                    row,
                    TargetOutcomeKind::RetryableFailed,
                    ReasonCode::TARGET_UNAVAILABLE,
                    "Target observation could not be recorded; previous state is preserved.",
                ));
                continue;
            }
            match self.extract_one(&target, state, cancel).await {
                Ok(()) => outcomes.push(outcome_for(
                    row,
                    TargetOutcomeKind::Applied,
                    ReasonCode::EXTRACTED,
                    "Validated extraction artifacts and extraction-stage state are retained.",
                )),
                Err(error) => {
                    let _ = state.record_extraction_failure(&observation).await;
                    outcomes.push(outcome_for(
                        row,
                        failure_kind(&error),
                        ReasonCode::EXTRACTION_FAILED,
                        "MinerU extraction failed; previous successful state is preserved.",
                    ));
                }
            }
        }
        if let Some(state) = writable {
            state.close().await;
        }
        Ok(outcomes)
    }

    async fn extract_one(
        &self,
        target: &PreparedTarget,
        state: &SqliteIndexState,
        cancel: &CancellationToken,
    ) -> Result<(), IndexError> {
        let bundle = match self.cached(&target.key).await {
            Ok(Some(bundle)) => bundle,
            Ok(None)
            | Err(IndexError::Storage(
                StorageError::InvalidEntry(_) | StorageError::Zip(_) | StorageError::UnsafeArtifactName(_),
            )) => {
                let resolved = self.source.resolve_attachment_bytes(&target.metadata).await?;
                if resolved.freshness != target.metadata.freshness {
                    return Err(IndexError::SourceChanged);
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
                            filename: target.metadata.freshness.filename.clone(),
                            stream: Box::pin(
                                stream.map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>),
                            ),
                        }
                    }
                };
                let extraction = self.backend.extract_input_with_cancel(input, cancel).await?;
                let dir = self.storage.cache_dir.clone();
                let key = target.key;
                tokio::task::spawn_blocking(move || {
                    let mut routes = StorageRoutes::default();
                    routes
                        .register(ProviderId::Mineru, Box::new(crate::semantic::extraction::mineru::MineruRehydrator));
                    routes.retain_bundle(
                        ProviderId::Mineru,
                        &ArtifactSink::Zip {
                            dir,
                            key,
                        },
                        extraction.bundle.as_ref(),
                    )
                })
                .await
                .map_err(|error| IndexError::Blocking(error.to_string()))??;
                self.cached(&target.key)
                    .await?
                    .ok_or_else(|| IndexError::Configuration("published cache entry disappeared".into()))?
            }
            Err(error) => return Err(error),
        };
        // The registered provider validator already parsed the document while
        // loading the retained bundle; extract never invokes the chunker.
        drop(bundle);
        let success = ExtractionSuccess {
            indexed_object_version: u64::try_from(target.metadata.version.0).ok(),
            indexed_at_ms: now_ms()?,
            payload_digest: target.payload_digest,
            freshness: target.metadata.freshness.clone(),
            extraction_processing_identity: self.processing.clone(),
            artifact_bundle_identity: target.key.hex(),
            provider_document_identity: target.document_id.clone(),
            parser_identity: MINERU_PARSER_SCHEMA_ID.into(),
            chunk_materialization_identity: None,
            chunk_manifest_digest: None,
            rendering_materialization_identity: None,
            provenance: materialize::provenance(&target.parent, &target.metadata, &self.processing),
        };
        state.record_extraction_success(&observation(target, self.source.library())?.target, &success).await?;
        Ok(())
    }
}

fn metadata_digest(parent: &ResolvedParentItem, metadata: &ResolvedAttachmentMetadata) -> Result<[u8; 32], IndexError> {
    let value = compose_payload(&[parent.payload_part()?, metadata.payload_part()?])?;
    let mut digest = Sha256::new();
    digest.update(b"zotero-mcp.zotero-payload.v1\0");
    digest.update(crate::semantic::zotero_payload::ZOTERO_PAYLOAD_VERSION.get().to_be_bytes());
    digest.update(canonical_json(&value)?.as_bytes());
    Ok(digest.finalize().into())
}

fn extraction_matches(
    prior: Option<&TargetRecord>,
    freshness: &AttachmentFreshnessIdentity,
    processing: &str,
) -> Result<bool, IndexError> {
    let Some(prior) = prior else {
        return Ok(false);
    };
    let Some(stored) = prior.indexed_freshness_json.as_deref() else {
        return Ok(false);
    };
    let stored: AttachmentFreshnessIdentity = serde_json::from_str(stored).map_err(StateError::from)?;
    Ok(stored == *freshness
        && prior.extraction_processing_identity.as_deref() == Some(processing)
        && prior.parser_identity.as_deref() == Some(MINERU_PARSER_SCHEMA_ID))
}

fn observation(target: &PreparedTarget, library: LibraryIdentity) -> Result<TargetObservation, IndexError> {
    Ok(TargetObservation {
        target: TargetIdentity::new(library, target.metadata.parent_key.clone(), target.metadata.key.clone())
            .map_err(StateError::from)?,
        source: target.metadata.observation.source,
        server_id: target.metadata.observation.server_id.clone(),
        object_version: u64::try_from(target.metadata.version.0).ok(),
        payload_digest: target.payload_digest,
        freshness: target.metadata.freshness.clone(),
        observed_at_ms: now_ms()?,
    })
}

fn now_ms() -> Result<u64, IndexError> {
    u64::try_from(chrono::Utc::now().timestamp_millis())
        .map_err(|_| IndexError::Configuration("system clock is before the Unix epoch".into()))
}

fn outcome_for(row: &PlanRow, kind: TargetOutcomeKind, reason: ReasonCode, message: &str) -> TargetOutcome {
    TargetOutcome::new(
        row.parent_key.clone(),
        row.attachment_key.clone(),
        row.logical_collection.clone().unwrap_or_default(),
        kind,
        reason,
        message.into(),
    )
}

fn failure_kind(error: &IndexError) -> TargetOutcomeKind {
    match error {
        IndexError::Extraction(
            MineruCliError::RejectedArgument(_)
            | MineruCliError::Spawn {
                ..
            }
            | MineruCliError::InvalidRequiredArtifact(_)
            | MineruCliError::UnsafeArtifactName(_)
            | MineruCliError::DuplicateArtifactName(_)
            | MineruCliError::NonRegularFile(_)
            | MineruCliError::NonUtf8ArtifactName(_)
            | MineruCliError::UnsafeInputFilename(_)
            | MineruCliError::IdentityEncoding(_),
        )
        | IndexError::Configuration(_)
        | IndexError::Parser(_)
        | IndexError::Materialization(_)
        | IndexError::Payload(_)
        | IndexError::Freshness(_)
        | IndexError::Identity(_)
        | IndexError::Plan(_) => TargetOutcomeKind::TerminalFailed,
        _ => TargetOutcomeKind::RetryableFailed,
    }
}
