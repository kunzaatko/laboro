//! Deterministic index plan and Outcome contracts.
//!
//! owns the phase-1 plan/result contract surface shared by index CLI delivery
//! and semantic planning:
//! - [`SelectorUnion`] — repeated Clap selectors as a validated set union.
//! - [`TargetOutcome`]/[`AggregateStatus`] — the stable per-target outcome and
//!   aggregate/exit contract.
//! - [`VectorSyncPlan`]/[`ConfirmedVectorSync`] — the immutable desired-state
//!   plan handed to Qdrant ingestion and its validated confirmation, with
//!   canonical JSON and the fixed plan digest defined by
//!   `sqlite-index-state-contract`.
//!
//! Delivery owns rendering; this module never renders.

// Phase 1 ships the plan/outcome contracts ahead of their Phase 2/3
// consumers (target resolution and orchestration); the allowance expires as
// those consumers land.
#![allow(dead_code)]

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::semantic::point_identity::{PointIdentityError, PointIdentityInputs};
use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

/// Canonical JSON serialization rules for plan snapshots: lexicographically
/// ordered object keys, stable list order (enforced by construction), one
/// integer/boolean/null representation, and rejection of non-finite values.
/// The default serde_json `Map` is already lexicographically ordered.
pub(crate) fn canonical_json(value: &serde_json::Value) -> Result<String, PlanContractError> {
    match value {
        serde_json::Value::Number(number) => {
            // JSON numbers with fractional or exponent form have multiple
            // textual representations; V1 payloads and plan data are
            // integral/boolean/string/null only, so floats are rejected.
            if !number.is_u64() && !number.is_i64() {
                return Err(PlanContractError::NonCanonicalNumber);
            }
            Ok(serde_json::to_string(value).unwrap_or_default())
        }
        serde_json::Value::String(_) | serde_json::Value::Bool(_) | serde_json::Value::Null => {
            Ok(serde_json::to_string(value).unwrap_or_default())
        }
        serde_json::Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(canonical_json).collect::<Result<_, _>>()?;
            Ok(format!("[{}]", rendered.join(",")))
        }
        serde_json::Value::Object(map) => {
            // serde_json's default map is a BTreeMap: lexicographic key order.
            let rendered: Vec<String> = map
                .iter()
                .map(|(key, value)| {
                    Ok(format!("{}:{}", serde_json::to_string(key).unwrap_or_default(), canonical_json(value)?))
                })
                .collect::<Result<_, PlanContractError>>()?;
            Ok(format!("{{{}}}", rendered.join(",")))
        }
    }
}

fn fixed_value_prefix() -> &'static [u8] {
    b"zotero-mcp.sync-plan.v1\0"
}

/// Computes the fixed plan digest: SHA-256 of the ASCII domain prefix followed
/// by the canonical JSON bytes.
pub(crate) fn plan_digest(canonical_json_bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(fixed_value_prefix());
    hasher.update(canonical_json_bytes);
    hasher.finalize().into()
}

/// Errors from plan/result contract construction, validation, or handoff.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum PlanContractError {
    #[error("duplicate desired point identity {uuid}")]
    DuplicatePointId {
        uuid: Uuid,
    },
    #[error("duplicate desired membership {collection}/{uuid}/{vector}")]
    DuplicateMembership {
        collection: String,
        uuid: Uuid,
        vector: String,
    },
    #[error("duplicate prior membership {uuid}/{vector}")]
    DuplicatePriorMembership {
        uuid: Uuid,
        vector: String,
    },
    #[error("duplicate deletion {uuid}")]
    DuplicateDeletion {
        uuid: Uuid,
    },
    #[error("invalid point-identity inputs: {0}")]
    PointIdentity(#[from] PointIdentityError),
    #[error("canonical JSON cannot represent non-integer number")]
    NonCanonicalNumber,
    #[error("stale confirmation: {field} does not match the plan")]
    StaleConfirmation {
        field: &'static str,
    },
    #[error("explicit workflow requires at least one selector (--all, --item, or --collection)")]
    NoSelectors,
    #[error("confirmed membership {uuid}/{vector} is neither desired nor retained in the plan")]
    ForeignMembership {
        uuid: Uuid,
        vector: String,
    },
}

/// Stable reason codes for target outcomes (open set; new reasons are added,
/// never repurposed). The contract stores the stable textual code so ledger
/// and delivery records remain comparable across versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReasonCode(&'static str);

impl ReasonCode {
    pub(crate) const NO_VECTOR_INPUT: Self = Self("no_vector_input");
    pub(crate) const TARGET_UNAVAILABLE: Self = Self("target_unavailable");
    pub(crate) const EXTRACTION_FAILED: Self = Self("extraction_failed");

    pub(crate) const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// One stable per-target outcome kind (`index-cli-selectors`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetOutcomeKind {
    Applied,
    Unchanged,
    Skipped,
    RetryableFailed,
    TerminalFailed,
    Deleted,
}

impl TargetOutcomeKind {
    pub(crate) const fn is_failure(self) -> bool {
        matches!(self, Self::RetryableFailed | Self::TerminalFailed)
    }
}

/// One resolved attachment target's stable outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetOutcome {
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) logical_collection: String,
    pub(crate) kind: TargetOutcomeKind,
    pub(crate) reason: ReasonCode,
    pub(crate) message: String,
}

impl TargetOutcome {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        parent_key: String,
        attachment_key: String,
        logical_collection: String,
        kind: TargetOutcomeKind,
        reason: ReasonCode,
        message: String,
    ) -> Self {
        Self {
            parent_key,
            attachment_key,
            logical_collection,
            kind,
            reason,
            message,
        }
    }
}

/// Aggregate status of one multi-target invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AggregateStatus {
    Complete,
    NoWork,
    Partial,
    Failed,
}

impl AggregateStatus {
    /// Aggregation rule (`index-cli-selectors`): `complete` when all
    /// executable targets succeed, `no_work` when there are no operations,
    /// `partial` when at least one target succeeds and at least one fails,
    /// and `failed` when no target succeeds and at least one fails.
    pub(crate) fn from_outcomes(outcomes: &[TargetOutcome]) -> Self {
        if outcomes.is_empty() {
            return Self::NoWork;
        }
        let failures = outcomes.iter().filter(|o| o.kind.is_failure()).count();
        if failures == 0 {
            Self::Complete
        } else if failures == outcomes.len() {
            Self::Failed
        } else {
            Self::Partial
        }
    }

    /// Process exit status: `0` for `complete`/`no_work`, `1` for
    /// `partial`/`failed`; Clap retains `2` for usage/parsing errors.
    pub(crate) const fn exit_code(self) -> i32 {
        match self {
            Self::Complete | Self::NoWork => 0,
            Self::Partial | Self::Failed => 1,
        }
    }
}

/// Explicit or default collection scope used by `--into` resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectionSelection {
    pub(crate) logical_key: String,
    pub(crate) qdrant_name: String,
}

/// The validated union of selector values from repeated Clap options.
///
/// The union is a set semantic: repeated or mixed selectors collapse to a
/// deduplicated union; `--all` combined with narrower selectors remains valid
/// and redundant. Target resolution (Zotero lookups) happens in the target
/// resolution phase; this type only carries the request shape.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SelectorUnion {
    pub(crate) collections: Vec<String>,
    pub(crate) items: Vec<String>,
    pub(crate) all: bool,
}

impl SelectorUnion {
    /// Builds the union from raw repeated CLI values, preserving first-seen
    /// order while discarding duplicates.
    pub(crate) fn new(collections: &[String], items: &[String], all: bool) -> Result<Self, PlanContractError> {
        // The union itself is representable empty (sync without selectors is
        // valid); explicit workflows validate the at-least-one-selector rule
        // separately through `require_explicit_selection`.
        Ok(Self {
            collections: dedup_preserve_order(collections),
            items: dedup_preserve_order(items),
            all,
        })
    }

    /// A union for an explicit workflow (`extract`/`add`): requires at least
    /// one selector clause (`--all` counts).
    pub(crate) fn require_explicit_selection(self) -> Result<Self, PlanContractError> {
        let has_clause = self.all || !self.collections.is_empty() || !self.items.is_empty();
        if !has_clause {
            return Err(PlanContractError::NoSelectors);
        }
        Ok(self)
    }
}

fn dedup_preserve_order(values: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values.iter().filter(|value| seen.insert((*value).clone())).cloned().collect()
}

/// One desired vector membership within a desired point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DesiredVectorMembership {
    pub(crate) name: String,
    pub(crate) embedding_profile: String,
    pub(crate) payload_path: String,
    pub(crate) input_digest: [u8; 32],
}

/// One desired point in the plan: identity inputs plus the complete multiform
/// payload snapshot and its desired vector memberships.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct DesiredPoint {
    pub(crate) inputs: PointIdentityInputs,
    pub(crate) payload: serde_json::Value,
    pub(crate) vectors: Vec<DesiredVectorMembership>,
}

/// One prior (retained) membership envelope used to prevent unsafe deletions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PriorMembership {
    pub(crate) point_uuid: Uuid,
    pub(crate) vector_name: String,
}

/// One explicit deletion operation (whole point or named vector).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PointDeletion {
    pub(crate) point_uuid: Uuid,
    pub(crate) vector_name: Option<String>,
}

/// The immutable desired-state plan passed to vector ingestion.
///
/// Construction sorts every list by its fixed key and rejects duplicate
/// identities, so two processes building the same desired state from different
/// iteration orders produce byte-identical canonical JSON and digests. The
/// plan carries the applied collection-schema generation and digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct VectorSyncPlan {
    pub(crate) job_id: Uuid,
    pub(crate) library: LibraryIdentity,
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) logical_collection: String,
    pub(crate) qdrant_collection: String,
    pub(crate) schema_generation: u64,
    pub(crate) schema_digest: [u8; 32],
    pub(crate) desired_points: Vec<DesiredPoint>,
    pub(crate) prior_memberships: Vec<PriorMembership>,
    pub(crate) deletions: Vec<PointDeletion>,
}

impl VectorSyncPlan {
    /// Builds an immutable sorted plan; duplicate desired points, memberships,
    /// prior memberships, or deletions are rejected deterministically.
    #[allow(clippy::too_many_arguments)] // mirrors the immutable ledger job columns one-to-one
    pub(crate) fn build(
        job_id: Uuid,
        library: LibraryIdentity,
        parent_key: String,
        attachment_key: String,
        selection: CollectionSelection,
        schema_generation: u64,
        schema_digest: [u8; 32],
        desired_points: Vec<DesiredPoint>,
        mut prior_memberships: Vec<PriorMembership>,
        mut deletions: Vec<PointDeletion>,
    ) -> Result<Self, PlanContractError> {
        // Desired points are keyed by the derived point UUID: reject
        // duplicates, then sort deterministically so identical desired state
        // built from different iteration orders serializes identically.
        let mut keyed_points: Vec<(Uuid, DesiredPoint)> = desired_points
            .into_iter()
            .map(|point| Ok((point.inputs.point_uuid()?, point)))
            .collect::<Result<_, PointIdentityError>>()?;
        {
            let mut seen = std::collections::HashSet::new();
            for (uuid, _) in &keyed_points {
                if !seen.insert(*uuid) {
                    return Err(PlanContractError::DuplicatePointId {
                        uuid: *uuid,
                    });
                }
            }
        }
        keyed_points.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let mut desired_points: Vec<DesiredPoint> = Vec::with_capacity(keyed_points.len());
        for (uuid, mut point) in keyed_points {
            point.vectors.sort_by(|a, b| a.name.cmp(&b.name));
            let mut seen_vectors = std::collections::HashSet::new();
            for vector in &point.vectors {
                if !seen_vectors.insert(vector.name.clone()) {
                    return Err(PlanContractError::DuplicateMembership {
                        collection: selection.logical_key.clone(),
                        uuid,
                        vector: vector.name.clone(),
                    });
                }
            }
            desired_points.push(point);
        }
        {
            let mut seen = std::collections::HashSet::new();
            for member in &prior_memberships {
                if !seen.insert((member.point_uuid, member.vector_name.clone())) {
                    return Err(PlanContractError::DuplicatePriorMembership {
                        uuid: member.point_uuid,
                        vector: member.vector_name.clone(),
                    });
                }
            }
        }
        prior_memberships.sort_by(|a, b| {
            a.point_uuid.as_bytes().cmp(b.point_uuid.as_bytes()).then_with(|| a.vector_name.cmp(&b.vector_name))
        });
        {
            let mut seen = std::collections::HashSet::new();
            for deletion in &deletions {
                if !seen.insert((deletion.point_uuid, deletion.vector_name.clone())) {
                    return Err(PlanContractError::DuplicateDeletion {
                        uuid: deletion.point_uuid,
                    });
                }
            }
        }
        deletions.sort_by(|a, b| {
            a.point_uuid.as_bytes().cmp(b.point_uuid.as_bytes()).then_with(|| a.vector_name.cmp(&b.vector_name))
        });
        Ok(Self {
            job_id,
            library,
            parent_key,
            attachment_key,
            logical_collection: selection.logical_key,
            qdrant_collection: selection.qdrant_name,
            schema_generation,
            schema_digest,
            desired_points,
            prior_memberships,
            deletions,
        })
    }

    /// Serializes the plan snapshot to canonical JSON (fixed list order and
    /// lexicographic object keys) and computes the fixed plan digest.
    pub(crate) fn snapshot(&self) -> Result<String, PlanContractError> {
        let value = serde_json::to_value(self).map_err(|_| PlanContractError::NonCanonicalNumber)?;
        canonical_json(&value)
    }

    pub(crate) fn digest(&self) -> Result<[u8; 32], PlanContractError> {
        let canonical = self.snapshot()?;
        Ok(plan_digest(canonical.as_bytes()))
    }
}

/// The confirmation returned by vector ingestion for one plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConfirmedVectorSync {
    pub(crate) job_id: Uuid,
    pub(crate) library_type: LibraryType,
    pub(crate) library_id: u64,
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) logical_collection: String,
    pub(crate) qdrant_collection: String,
    pub(crate) schema_generation: u64,
    pub(crate) plan_digest: [u8; 32],
    pub(crate) resulting_memberships: Vec<PriorMembership>,
}

impl ConfirmedVectorSync {
    /// Validates the confirmation against its plan (`sqlite-index-state-
    /// contract`): identity, target, collection, job, generation, and digest
    /// must match before the orchestrator commits the ledger transition.
    /// Resulting memberships must be unique and refer either to a desired
    /// point/vector pair in the plan or to a retained prior membership.
    pub(crate) fn validate_against(&self, plan: &VectorSyncPlan) -> Result<(), PlanContractError> {
        let mismatch = |field| PlanContractError::StaleConfirmation {
            field,
        };
        if self.job_id != plan.job_id {
            return Err(mismatch("job_id"));
        }
        if (self.library_type, self.library_id) != (plan.library.library_type(), plan.library.library_id()) {
            return Err(mismatch("library identity"));
        }
        if self.parent_key != plan.parent_key {
            return Err(mismatch("parent_key"));
        }
        if self.attachment_key != plan.attachment_key {
            return Err(mismatch("attachment_key"));
        }
        if self.logical_collection != plan.logical_collection {
            return Err(mismatch("logical_collection"));
        }
        if self.qdrant_collection != plan.qdrant_collection {
            return Err(mismatch("qdrant_collection"));
        }
        if self.schema_generation != plan.schema_generation {
            return Err(mismatch("schema_generation"));
        }
        if self.plan_digest != plan.digest()? {
            return Err(mismatch("plan_digest"));
        }
        {
            let mut seen = std::collections::HashSet::new();
            for membership in &self.resulting_memberships {
                if !seen.insert((membership.point_uuid, membership.vector_name.clone())) {
                    return Err(PlanContractError::DuplicatePriorMembership {
                        uuid: membership.point_uuid,
                        vector: membership.vector_name.clone(),
                    });
                }
            }
        }
        let point_vectors = |uuid: &Uuid| -> Option<Vec<String>> {
            plan.desired_points
                .iter()
                .find(|point| point.inputs.point_uuid().ok().as_ref() == Some(uuid))
                .map(|point| point.vectors.iter().map(|vector| vector.name.clone()).collect())
        };
        for membership in &self.resulting_memberships {
            if plan.prior_memberships.iter().any(|prior| prior.point_uuid == membership.point_uuid) {
                continue;
            }
            match point_vectors(&membership.point_uuid) {
                Some(vectors) if vectors.contains(&membership.vector_name) => {}
                _ => {
                    return Err(PlanContractError::ForeignMembership {
                        uuid: membership.point_uuid,
                        vector: membership.vector_name.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}
