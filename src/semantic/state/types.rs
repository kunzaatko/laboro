//! Concrete persisted contracts for the orchestrator-owned SQLite ledger.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::semantic::planning::VectorSyncPlan;
use crate::semantic::provenance::CanonicalProvenance;
use crate::zotero::indexing_source::{AttachmentFreshnessIdentity, LibraryIdentity, ObservationSource, ServerId};

/// A library-scoped parent/attachment identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TargetIdentity {
    pub(crate) library: LibraryIdentity,
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
}

impl TargetIdentity {
    pub(crate) fn new(
        library: LibraryIdentity,
        parent_key: impl Into<String>,
        attachment_key: impl Into<String>,
    ) -> Result<Self, StateContractError> {
        let parent_key = parent_key.into();
        let attachment_key = attachment_key.into();
        validate_zotero_key(&parent_key)?;
        validate_zotero_key(&attachment_key)?;
        Ok(Self {
            library,
            parent_key,
            attachment_key,
        })
    }
}

/// Current curated Zotero observation. Recording it never changes the last
/// successful extraction identities; those are committed separately only
/// after a validated durable cache publication.
#[derive(Debug, Clone)]
pub(crate) struct TargetObservation {
    pub(crate) target: TargetIdentity,
    pub(crate) source: ObservationSource,
    pub(crate) server_id: Option<ServerId>,
    pub(crate) object_version: Option<u64>,
    pub(crate) payload_digest: [u8; 32],
    pub(crate) freshness: AttachmentFreshnessIdentity,
    pub(crate) observed_at_ms: u64,
}

/// Successful extraction facts written after cache validation and durable
/// publication have completed.
#[derive(Debug, Clone)]
pub(crate) struct ExtractionSuccess {
    pub(crate) indexed_object_version: Option<u64>,
    pub(crate) indexed_at_ms: u64,
    pub(crate) payload_digest: [u8; 32],
    pub(crate) freshness: AttachmentFreshnessIdentity,
    pub(crate) extraction_processing_identity: String,
    pub(crate) artifact_bundle_identity: String,
    pub(crate) provider_document_identity: String,
    pub(crate) parser_identity: String,
    pub(crate) chunk_materialization_identity: Option<String>,
    pub(crate) chunk_manifest_digest: Option<[u8; 32]>,
    pub(crate) rendering_materialization_identity: Option<String>,
    pub(crate) provenance: CanonicalProvenance,
}

/// Concrete target row returned by ledger reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetRecord {
    pub(crate) identity: TargetIdentity,
    pub(crate) observation_source: Option<ObservationSource>,
    pub(crate) server_id: Option<String>,
    pub(crate) object_version: Option<u64>,
    pub(crate) current_payload_digest: Option<[u8; 32]>,
    pub(crate) current_freshness_json: Option<String>,
    pub(crate) indexed_payload_digest: Option<[u8; 32]>,
    pub(crate) indexed_freshness_json: Option<String>,
    pub(crate) indexed_object_version: Option<u64>,
    pub(crate) indexed_at_ms: Option<u64>,
    pub(crate) extraction_processing_identity: Option<String>,
    pub(crate) artifact_bundle_identity: Option<String>,
    pub(crate) provider_document_identity: Option<String>,
    pub(crate) parser_identity: Option<String>,
    pub(crate) chunk_materialization_identity: Option<String>,
    pub(crate) chunk_manifest_digest: Option<[u8; 32]>,
    pub(crate) rendering_materialization_identity: Option<String>,
    pub(crate) provenance_json: Option<String>,
    pub(crate) extraction_status: ExtractionStatus,
    pub(crate) target_status: TargetStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtractionStatus {
    Never,
    Current,
    Stale,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetStatus {
    Available,
    Removed,
}

/// Collection-scoped synchronization scope key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ScopeIdentity {
    pub(crate) target: TargetIdentity,
    pub(crate) logical_collection: String,
}

impl ScopeIdentity {
    pub(crate) fn new(
        target: TargetIdentity,
        logical_collection: impl Into<String>,
    ) -> Result<Self, StateContractError> {
        let logical_collection = logical_collection.into();
        validate_nonempty_text("logical collection", &logical_collection)?;
        Ok(Self {
            target,
            logical_collection,
        })
    }
}

/// One collection-target row, including collection-local generations and
/// merged schema staleness declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectionTargetRecord {
    pub(crate) identity: ScopeIdentity,
    pub(crate) qdrant_collection: String,
    pub(crate) desired_generation: u64,
    pub(crate) applied_generation: u64,
    pub(crate) active_job_id: Option<Uuid>,
    pub(crate) provider_payload_version: Option<u64>,
    pub(crate) status: CollectionTargetStatus,
    pub(crate) stale_vectors: Vec<String>,
    pub(crate) stale_indexes: Vec<String>,
    pub(crate) last_success_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CollectionTargetStatus {
    Current,
    Stale,
    Deleting,
    Removed,
}

/// Full ledger membership row. UUID and digest columns are validated as their
/// fixed-width binary representations when read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PointMembershipRecord {
    pub(crate) point_uuid: Uuid,
    pub(crate) vector_name: String,
    pub(crate) embedding_profile: String,
    pub(crate) embedding_profile_digest: [u8; 32],
    pub(crate) payload_path: String,
    pub(crate) input_digest: [u8; 32],
    pub(crate) applied_generation: u64,
    pub(crate) lifecycle: MembershipLifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MembershipLifecycle {
    Active,
    Retired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobOperation {
    Upsert,
    Deletion,
}

/// A persistable desired-plan draft with explicit target-removal intent.
/// Ordinary point/vector removals remain an upsert; authoritative target
/// deletion is never inferred from an empty desired-point set.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ImmutableJobDraft {
    pub(crate) operation: JobOperation,
    pub(crate) plan: VectorSyncPlan,
}

impl ImmutableJobDraft {
    pub(crate) fn upsert(plan: VectorSyncPlan) -> Self {
        Self {
            operation: JobOperation::Upsert,
            plan,
        }
    }

    pub(crate) fn deletion(plan: VectorSyncPlan) -> Self {
        Self {
            operation: JobOperation::Deletion,
            plan,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobState {
    Pending,
    Dispatching,
    Retryable,
    Applied,
    Failed,
}

/// A compact immutable job row. The complete plan snapshot is present only
/// while the job remains replayable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyncJobRecord {
    pub(crate) job_id: Uuid,
    pub(crate) scope: ScopeIdentity,
    pub(crate) target_generation: u64,
    pub(crate) operation: JobOperation,
    pub(crate) plan_digest: [u8; 32],
    pub(crate) snapshot_json: Option<String>,
    pub(crate) state: JobState,
    pub(crate) attempt_count: u64,
    pub(crate) last_error_category: Option<String>,
    pub(crate) last_error_message: Option<String>,
    pub(crate) created_at_ms: u64,
    pub(crate) updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EnqueueResult {
    Created(SyncJobRecord),
    Reused(SyncJobRecord),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClaimResult {
    Claimed(SyncJobRecord),
    BusyRetryable(SyncJobRecord),
    TerminalFailed(SyncJobRecord),
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureDisposition {
    Retryable,
    Terminal,
}

/// Bounded, structured diagnostic persisted with a failed job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JobFailure {
    pub(crate) category: String,
    pub(crate) message: String,
    pub(crate) disposition: FailureDisposition,
}

impl JobFailure {
    pub(crate) fn new(
        category: impl Into<String>,
        message: impl Into<String>,
        disposition: FailureDisposition,
    ) -> Result<Self, StateContractError> {
        let category = category.into();
        let message = message.into();
        validate_failure_diagnostic(&category, &message)?;
        Ok(Self {
            category,
            message,
            disposition,
        })
    }
}

/// Source-specific library cursor partition. Web uses the independent fixed
/// identity `web`; local rows require the Zotero server ID.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct CursorPartition {
    pub(crate) source: ObservationSource,
    pub(crate) server_identity: String,
    pub(crate) library: LibraryIdentity,
}

impl CursorPartition {
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(
        source: ObservationSource,
        server_id: Option<&ServerId>,
        library: LibraryIdentity,
    ) -> Result<Self, StateContractError> {
        let server_identity = match (source, server_id) {
            (ObservationSource::Local, Some(server)) if !server.0.is_empty() => server.0.clone(),
            (ObservationSource::Local, _) => {
                return Err(StateContractError::Invalid("local cursor requires Zotero-Server-ID"));
            }
            (ObservationSource::Web, None) => "web".to_owned(),
            (ObservationSource::Web, Some(_)) => {
                return Err(StateContractError::Invalid("Web cursor cannot carry Zotero-Server-ID"));
            }
        };
        Ok(Self {
            source,
            server_identity,
            library,
        })
    }
}

/// One stable, unscoped source interval and all immutable job drafts derived
/// from it. Construction proves every observed library version agrees with the
/// candidate cursor and prevents scoped intervals entering the atomic API.
#[derive(Debug, Clone)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct StableSourceInterval {
    pub(crate) partition: CursorPartition,
    pub(crate) expected_cursor: Option<u64>,
    pub(crate) candidate_cursor: u64,
    pub(crate) jobs: Vec<ImmutableJobDraft>,
}

impl StableSourceInterval {
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(
        partition: CursorPartition,
        expected_cursor: Option<u64>,
        observed_library_versions: &[u64],
        candidate_cursor: u64,
        scoped: bool,
        jobs: Vec<ImmutableJobDraft>,
    ) -> Result<Self, StateContractError> {
        if scoped {
            return Err(StateContractError::Invalid("scoped sync cannot advance the library cursor"));
        }
        if observed_library_versions.is_empty()
            || observed_library_versions.iter().any(|version| *version != candidate_cursor)
        {
            return Err(StateContractError::Invalid("source interval observations are unstable"));
        }
        if expected_cursor.is_some_and(|version| candidate_cursor < version) {
            return Err(StateContractError::Invalid("source cursor cannot move backwards"));
        }
        if jobs.iter().any(|job| job.plan.library != partition.library) {
            return Err(StateContractError::Invalid("source interval plan belongs to another library"));
        }
        Ok(Self {
            partition,
            expected_cursor,
            candidate_cursor,
            jobs,
        })
    }
}

/// Persisted named-vector and payload-index declarations. Schema values stay
/// concrete JSON contracts and do not mirror Qdrant SDK types.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CollectionSchemaSnapshot {
    pub(crate) vectors: BTreeMap<String, Value>,
    pub(crate) payload_indexes: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) enum SchemaClaimResult {
    Claimed {
        generation: u64,
        digest: [u8; 32],
    },
    AlreadyApplied {
        generation: u64,
        digest: [u8; 32],
    },
    BusyRetryable {
        generation: u64,
        digest: [u8; 32],
    },
    TerminalFailed {
        generation: u64,
        digest: [u8; 32],
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectionSchemaRecord {
    pub(crate) logical_collection: String,
    pub(crate) desired_generation: u64,
    pub(crate) desired_digest: Option<[u8; 32]>,
    pub(crate) desired_snapshot_json: Option<String>,
    pub(crate) applied_generation: u64,
    pub(crate) applied_digest: Option<[u8; 32]>,
    pub(crate) applied_snapshot_json: Option<String>,
    pub(crate) active_generation: Option<u64>,
    pub(crate) state: SchemaReconcileState,
    pub(crate) last_error_category: Option<String>,
    pub(crate) last_error_message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchemaReconcileState {
    Pending,
    Reconciling,
    Retryable,
    Applied,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct SchemaFailure {
    pub(crate) category: String,
    pub(crate) message: String,
    pub(crate) disposition: FailureDisposition,
}

impl SchemaFailure {
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(
        category: impl Into<String>,
        message: impl Into<String>,
        disposition: FailureDisposition,
    ) -> Result<Self, StateContractError> {
        let category = category.into();
        let message = message.into();
        validate_failure_diagnostic(&category, &message)?;
        Ok(Self {
            category,
            message,
            disposition,
        })
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum StateContractError {
    #[error("invalid ledger value: {0}")]
    Invalid(&'static str),
}

pub(crate) fn validate_zotero_key(value: &str) -> Result<(), StateContractError> {
    if value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()) {
        Ok(())
    } else {
        Err(StateContractError::Invalid("Zotero key must be eight uppercase ASCII letters or digits"))
    }
}

pub(crate) fn validate_nonempty_text(name: &'static str, value: &str) -> Result<(), StateContractError> {
    if !value.trim().is_empty() {
        Ok(())
    } else {
        Err(StateContractError::Invalid(name))
    }
}

pub(super) fn validate_failure_diagnostic(category: &str, message: &str) -> Result<(), StateContractError> {
    if category.trim().is_empty() {
        return Err(StateContractError::Invalid("error category"));
    }
    validate_bounded_text("error category", category, 64)?;
    validate_bounded_text("error message", message, 512)?;
    Ok(())
}

fn validate_bounded_text(name: &'static str, value: &str, max_bytes: usize) -> Result<(), StateContractError> {
    if value.len() <= max_bytes {
        Ok(())
    } else {
        Err(StateContractError::Invalid(name))
    }
}
