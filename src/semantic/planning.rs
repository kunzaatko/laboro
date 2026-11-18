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
pub(crate) fn canonical_json(value: &serde_json::Value) -> Result<String, PlanContractError> {
    match value {
        serde_json::Value::Number(number) => {
            // JSON numbers with fractional or exponent form have multiple
            // textual representations; V1 payloads and plan data are
            // integral/boolean/string/null only, so floats are rejected.
            if !number.is_u64() && !number.is_i64() {
                return Err(PlanContractError::NonCanonicalNumber);
            }
            Ok(serialize_value(value)?)
        }
        serde_json::Value::String(_) | serde_json::Value::Bool(_) | serde_json::Value::Null => {
            Ok(serialize_value(value)?)
        }
        serde_json::Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(canonical_json).collect::<Result<_, _>>()?;
            Ok(format!("[{}]", rendered.join(",")))
        }
        serde_json::Value::Object(map) => {
            // Sort explicitly: the digest must not depend on whether the
            // dependency graph enables serde_json's `preserve_order` feature.
            let mut entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
            entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
            let rendered: Vec<String> = entries
                .into_iter()
                .map(|(key, value)| {
                    let encoded_key = serialize_value(&serde_json::Value::String(key.clone()))?;
                    Ok(format!("{}:{}", encoded_key, canonical_json(value)?))
                })
                .collect::<Result<_, PlanContractError>>()?;
            Ok(format!("{{{}}}", rendered.join(",")))
        }
    }
}

/// Serializes an already-validated JSON scalar; failure is modeled as a
/// contract error instead of silently degrading the digest input.
fn serialize_value(value: &serde_json::Value) -> Result<String, PlanContractError> {
    serde_json::to_string(value).map_err(|_| PlanContractError::InvalidCanonicalJson)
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
    #[error(
        "deletion {uuid} with vector {vector:?} references neither a desired point nor a retained prior membership"
    )]
    UnknownDeletion {
        uuid: Uuid,
        vector: Option<String>,
    },
    #[error("invalid point-identity inputs: {0}")]
    PointIdentity(#[from] PointIdentityError),
    #[error("canonical JSON cannot represent non-integer number")]
    NonCanonicalNumber,
    #[error("canonical JSON serialization failed")]
    InvalidCanonicalJson,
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
    #[error("{field} must be a positive synchronization generation")]
    InvalidGeneration {
        field: &'static str,
    },
    #[error("desired point {uuid} belongs to another library or attachment target")]
    ForeignPoint {
        uuid: Uuid,
    },
    #[error("deletion contradicts desired membership for point {uuid}")]
    ConflictingDeletion {
        uuid: Uuid,
    },
    #[error("confirmed memberships do not match the complete planned result")]
    IncompleteConfirmation,
    #[error("selected input digest does not match input bytes for point {uuid}, vector {vector}")]
    InputDigestMismatch {
        uuid: Uuid,
        vector: String,
    },
    #[error("invalid immutable plan snapshot: {0}")]
    InvalidSnapshot(String),
}

/// Stable reason codes for target outcomes (open set; new reasons are added,
/// never repurposed). The contract stores the stable textual code so ledger
/// and delivery records remain comparable across versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReasonCode(&'static str);

impl ReasonCode {
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) const NO_VECTOR_INPUT: Self = Self("no_vector_input");
    pub(crate) const TARGET_UNAVAILABLE: Self = Self("target_unavailable");
    pub(crate) const EXTRACTION_FAILED: Self = Self("extraction_failed");
    pub(crate) const EXTRACTED: Self = Self("extracted");
    pub(crate) const UNCHANGED: Self = Self("unchanged");
    pub(crate) const INCOMPATIBLE_ATTACHMENT: Self = Self("incompatible_attachment");

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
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
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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
        let successes = outcomes
            .iter()
            .filter(|outcome| {
                matches!(
                    outcome.kind,
                    TargetOutcomeKind::Applied | TargetOutcomeKind::Unchanged | TargetOutcomeKind::Deleted
                )
            })
            .count();
        if failures == 0 {
            if outcomes
                .iter()
                .any(|outcome| matches!(outcome.kind, TargetOutcomeKind::Applied | TargetOutcomeKind::Deleted))
            {
                Self::Complete
            } else {
                Self::NoWork
            }
        } else if successes == 0 {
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
    /// order while discarding duplicates. Infallible: the union itself is
    /// representable empty (sync without selectors is valid); explicit
    /// workflows enforce the at-least-one rule via
    /// [`SelectorUnion::require_explicit_selection`].
    pub(crate) fn new(collections: &[String], items: &[String], all: bool) -> Self {
        Self {
            collections: dedup_preserve_order(collections),
            items: dedup_preserve_order(items),
            all,
        }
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
    pub(crate) embedding_profile_digest: [u8; 32],
    pub(crate) payload_path: String,
    pub(crate) input: String,
    pub(crate) input_digest: [u8; 32],
}

/// One desired point in the plan: identity inputs plus the complete multiform
/// payload snapshot and its desired vector inputs. Immutable replay decodes
/// identities through their validating constructors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
#[serde(try_from = "VectorSyncPlanSnapshot")]
pub(crate) struct VectorSyncPlan {
    pub(crate) job_id: Uuid,
    pub(crate) library: LibraryIdentity,
    pub(crate) parent_key: String,
    pub(crate) attachment_key: String,
    pub(crate) logical_collection: String,
    pub(crate) qdrant_collection: String,
    pub(crate) target_generation: u64,
    pub(crate) schema_generation: u64,
    pub(crate) schema_digest: [u8; 32],
    pub(crate) desired_points: Vec<DesiredPoint>,
    pub(crate) prior_memberships: Vec<PriorMembership>,
    pub(crate) deletions: Vec<PointDeletion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VectorSyncPlanSnapshot {
    job_id: Uuid,
    library: LibraryIdentity,
    parent_key: String,
    attachment_key: String,
    logical_collection: String,
    qdrant_collection: String,
    target_generation: u64,
    schema_generation: u64,
    schema_digest: [u8; 32],
    desired_points: Vec<DesiredPoint>,
    prior_memberships: Vec<PriorMembership>,
    deletions: Vec<PointDeletion>,
}

impl TryFrom<VectorSyncPlanSnapshot> for VectorSyncPlan {
    type Error = PlanContractError;

    fn try_from(value: VectorSyncPlanSnapshot) -> Result<Self, Self::Error> {
        Self::build(
            value.job_id,
            value.library,
            value.parent_key,
            value.attachment_key,
            CollectionSelection {
                logical_key: value.logical_collection,
                qdrant_name: value.qdrant_collection,
            },
            value.target_generation,
            value.schema_generation,
            value.schema_digest,
            value.desired_points,
            value.prior_memberships,
            value.deletions,
        )
    }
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
        target_generation: u64,
        schema_generation: u64,
        schema_digest: [u8; 32],
        desired_points: Vec<DesiredPoint>,
        mut prior_memberships: Vec<PriorMembership>,
        mut deletions: Vec<PointDeletion>,
    ) -> Result<Self, PlanContractError> {
        for (field, generation) in [("target_generation", target_generation), ("schema_generation", schema_generation)]
        {
            if generation == 0 {
                return Err(PlanContractError::InvalidGeneration {
                    field,
                });
            }
        }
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
        for (uuid, point) in &mut keyed_points {
            if !point.inputs.is_for_target(library, &parent_key, &attachment_key) {
                return Err(PlanContractError::ForeignPoint {
                    uuid: *uuid,
                });
            }
            point.vectors.sort_by(|a, b| a.name.cmp(&b.name));
            let mut seen_vectors = std::collections::HashSet::new();
            for vector in &point.vectors {
                let expected: [u8; 32] = Sha256::digest(vector.input.as_bytes()).into();
                if vector.input_digest != expected {
                    return Err(PlanContractError::InputDigestMismatch {
                        uuid: *uuid,
                        vector: vector.name.clone(),
                    });
                }
                if !seen_vectors.insert(vector.name.clone()) {
                    return Err(PlanContractError::DuplicateMembership {
                        collection: selection.logical_key.clone(),
                        uuid: *uuid,
                        vector: vector.name.clone(),
                    });
                }
            }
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
        // Deletions must reference points that exist in this plan's desired
        // set or priors (a phantom deletion would be an unsigned no-op and
        // must fail plan construction), must not duplicate an existing
        // operation, and a named-vector deletion must name a vector that the
        // point either desires or retains.
        {
            let mut seen = std::collections::HashSet::new();
            for deletion in &deletions {
                if keyed_points.iter().any(|(uuid, point)| {
                    *uuid == deletion.point_uuid
                        && deletion
                            .vector_name
                            .as_ref()
                            .is_none_or(|name| point.vectors.iter().any(|vector| &vector.name == name))
                }) {
                    return Err(PlanContractError::ConflictingDeletion {
                        uuid: deletion.point_uuid,
                    });
                }
                if !seen.insert((deletion.point_uuid, deletion.vector_name.clone())) {
                    return Err(PlanContractError::DuplicateDeletion {
                        uuid: deletion.point_uuid,
                    });
                }
                let desired = keyed_points.iter().any(|(uuid, point)| {
                    uuid == &deletion.point_uuid
                        && deletion
                            .vector_name
                            .as_ref()
                            .map(|vector| point.vectors.iter().any(|member| &member.name == vector))
                            .unwrap_or(true)
                });
                let retained = prior_memberships.iter().any(|prior| {
                    prior.point_uuid == deletion.point_uuid
                        && deletion.vector_name.as_ref().map(|vector| &prior.vector_name == vector).unwrap_or(true)
                });
                if !desired && !retained {
                    return Err(PlanContractError::UnknownDeletion {
                        uuid: deletion.point_uuid,
                        vector: deletion.vector_name.clone(),
                    });
                }
            }
        }
        deletions.sort_by(|a, b| {
            a.point_uuid.as_bytes().cmp(b.point_uuid.as_bytes()).then_with(|| a.vector_name.cmp(&b.vector_name))
        });
        let desired_points: Vec<DesiredPoint> = keyed_points.into_iter().map(|(_, point)| point).collect();
        Ok(Self {
            job_id,
            library,
            parent_key,
            attachment_key,
            logical_collection: selection.logical_key,
            qdrant_collection: selection.qdrant_name,
            target_generation,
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

    /// Replays only canonical snapshots through all domain constructors.
    pub(crate) fn from_snapshot(snapshot: &str) -> Result<Self, PlanContractError> {
        let value: Self =
            serde_json::from_str(snapshot).map_err(|error| PlanContractError::InvalidSnapshot(error.to_string()))?;
        if value.snapshot()? != snapshot {
            return Err(PlanContractError::InvalidSnapshot("snapshot is not canonically encoded".into()));
        }
        Ok(value)
    }

    /// Complete result: prior pairs minus explicit removals, plus desired pairs.
    pub(crate) fn expected_memberships(&self) -> Result<Vec<PriorMembership>, PlanContractError> {
        let mut pairs: std::collections::BTreeSet<(Uuid, String)> =
            self.prior_memberships.iter().map(|member| (member.point_uuid, member.vector_name.clone())).collect();
        for deletion in &self.deletions {
            pairs.retain(|(point, vector)| {
                *point != deletion.point_uuid || deletion.vector_name.as_ref().is_some_and(|removed| removed != vector)
            });
        }
        for point in &self.desired_points {
            let uuid = point.inputs.point_uuid()?;
            for vector in &point.vectors {
                pairs.insert((uuid, vector.name.clone()));
            }
        }
        Ok(pairs
            .into_iter()
            .map(|(point_uuid, vector_name)| PriorMembership {
                point_uuid,
                vector_name,
            })
            .collect())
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
    pub(crate) target_generation: u64,
    pub(crate) schema_generation: u64,
    pub(crate) schema_digest: [u8; 32],
    pub(crate) plan_digest: [u8; 32],
    pub(crate) resulting_memberships: Vec<PriorMembership>,
}

impl ConfirmedVectorSync {
    /// Validates the confirmation against its plan (`sqlite-index-state-
    /// contract`): identity, target, collection, job, generation, and digest
    /// must match before the orchestrator commits the ledger transition.
    /// Resulting memberships must be unique and equal the complete desired and
    /// retained result after explicit deletions, not merely a valid subset.
    pub(crate) fn validate_against(&self, plan: &VectorSyncPlan) -> Result<(), PlanContractError> {
        let mismatch = |field| PlanContractError::StaleConfirmation {
            field,
        };
        if self.job_id != plan.job_id {
            return Err(mismatch("job_id"));
        }
        if (self.library_type, self.library_id) != (plan.library.library_type, plan.library.library_id) {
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
        if self.target_generation != plan.target_generation {
            return Err(mismatch("target_generation"));
        }
        if self.schema_digest != plan.schema_digest {
            return Err(mismatch("schema_digest"));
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
            // A retained prior membership is only acceptable as the full
            // (point, vector) pair; a point UUID alone never authorizes an
            // arbitrary vector name onto the resulting ledger.
            let retained_prior = plan
                .prior_memberships
                .iter()
                .any(|prior| prior.point_uuid == membership.point_uuid && prior.vector_name == membership.vector_name);
            if retained_prior {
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
        let mut result = self.resulting_memberships.clone();
        result.sort_by(|left, right| {
            left.point_uuid.cmp(&right.point_uuid).then_with(|| left.vector_name.cmp(&right.vector_name))
        });
        if result != plan.expected_memberships()? {
            return Err(PlanContractError::IncompleteConfirmation);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::provider::ProviderId;
    use crate::zotero::indexing_source::AttachmentFreshnessIdentity;

    fn library() -> LibraryIdentity {
        LibraryIdentity::new(LibraryType::Users, 42)
    }

    fn outcome(kind: TargetOutcomeKind) -> TargetOutcome {
        TargetOutcome::new(
            "ABCD1234".to_owned(),
            "EFGH5678".to_owned(),
            "papers".to_owned(),
            kind,
            ReasonCode::TARGET_UNAVAILABLE,
            "test".to_owned(),
        )
    }

    fn collection_selection() -> CollectionSelection {
        CollectionSelection {
            logical_key: "papers".to_owned(),
            qdrant_name: "papers-default".to_owned(),
        }
    }

    fn point(fixture: &PointFixture) -> DesiredPoint {
        DesiredPoint {
            inputs: fixture.inputs.clone(),
            payload: fixture.payload.clone(),
            vectors: fixture.vectors.clone(),
        }
    }

    #[derive(Clone)]
    struct PointFixture {
        inputs: PointIdentityInputs,
        payload: serde_json::Value,
        vectors: Vec<DesiredVectorMembership>,
    }

    fn fixture_point(attachment_key: &str, ordinal: usize, vector_name: &str, embedding_profile: &str) -> PointFixture {
        let freshness = AttachmentFreshnessIdentity::new(library(), attachment_key, "Report.pdf", None, None, None)
            .expect("valid freshness");
        let inputs = PointIdentityInputs::new(
            library(),
            "ZPARENT1",
            attachment_key,
            freshness,
            ProviderId::Mineru,
            "extraction-1",
            "doc-1",
            "native",
            "cfg-1",
            ordinal,
        )
        .expect("valid inputs");
        PointFixture {
            inputs,
            payload: serde_json::json!({ "ordinal": ordinal }),
            vectors: vec![DesiredVectorMembership {
                name: vector_name.to_owned(),
                embedding_profile: embedding_profile.to_owned(),
                embedding_profile_digest: [5; 32],
                payload_path: format!("chunk.{vector_name}"),
                input: "example".to_owned(),
                input_digest: Sha256::digest(b"example").into(),
            }],
        }
    }

    // --- aggregation and exit mapping ---

    #[test]
    fn aggregation_matrix_follows_the_contract() {
        assert_eq!(AggregateStatus::from_outcomes(&[]), AggregateStatus::NoWork);
        assert_eq!(AggregateStatus::from_outcomes(&[outcome(TargetOutcomeKind::Applied)]), AggregateStatus::Complete);
        assert_eq!(
            AggregateStatus::from_outcomes(&[
                outcome(TargetOutcomeKind::Applied),
                outcome(TargetOutcomeKind::RetryableFailed),
            ]),
            AggregateStatus::Partial
        );
        assert_eq!(
            AggregateStatus::from_outcomes(&[outcome(TargetOutcomeKind::TerminalFailed)]),
            AggregateStatus::Failed
        );
    }

    #[test]
    fn exit_codes_map_success_to_zero_and_mixed_to_one() {
        assert_eq!(AggregateStatus::Complete.exit_code(), 0);
        assert_eq!(AggregateStatus::NoWork.exit_code(), 0);
        assert_eq!(AggregateStatus::Partial.exit_code(), 1);
        assert_eq!(AggregateStatus::Failed.exit_code(), 1);
        // retryable and terminal failures compose into partial, exit 1
        let partial = AggregateStatus::from_outcomes(&[
            outcome(TargetOutcomeKind::Unchanged),
            outcome(TargetOutcomeKind::RetryableFailed),
            outcome(TargetOutcomeKind::TerminalFailed),
        ]);
        assert_eq!(partial, AggregateStatus::Partial);
        assert_eq!(partial.exit_code(), 1);
    }

    // --- selector union ---

    #[test]
    fn selector_union_deduplicates_preserving_first_seen_order() {
        let union = SelectorUnion::new(
            &["b".to_owned(), "a".to_owned(), "b".to_owned()],
            &["x".to_owned(), "x".to_owned()],
            false,
        );
        assert_eq!(union.collections, vec!["b".to_owned(), "a".to_owned()]);
        assert_eq!(union.items, vec!["x".to_owned()]);
    }

    #[test]
    fn explicit_selection_requires_a_clause() {
        assert!(SelectorUnion::new(&[], &[], false).require_explicit_selection().is_err());
        assert!(SelectorUnion::new(&[], &[], true).require_explicit_selection().is_ok());
        assert!(SelectorUnion::new(&["papers".to_owned()], &[], false).require_explicit_selection().is_ok());
    }

    // --- canonical JSON and digest ---

    #[test]
    fn canonical_json_orders_keys_and_rejects_floats() {
        let object = serde_json::json!({ "z": 1, "a": true });
        assert_eq!(canonical_json(&object).expect("canonical"), r#"{"a":true,"z":1}"#);
        let float = serde_json::json!(1.5);
        assert!(matches!(canonical_json(&float), Err(PlanContractError::NonCanonicalNumber)));
    }

    #[test]
    fn canonical_json_is_independent_of_insertion_order() {
        let mut forward = serde_json::Map::new();
        let mut reverse = serde_json::Map::new();
        for key in ["a", "b", "ä", "z"] {
            forward.insert(key.into(), serde_json::json!({ "y": 1, "x": [{ "d": 2, "c": 3 }] }));
        }
        for key in ["z", "ä", "b", "a"] {
            reverse.insert(key.into(), serde_json::json!({ "x": [{ "c": 3, "d": 2 }], "y": 1 }));
        }
        let forward = canonical_json(&serde_json::Value::Object(forward)).expect("canonical");
        let reverse = canonical_json(&serde_json::Value::Object(reverse)).expect("canonical");
        assert_eq!(forward, reverse);
        assert!(forward.starts_with(r#"{"a":{"x":[{"c":3,"d":2}],"y":1},"b":"#));
    }

    // --- plan construction ---

    fn digest() -> [u8; 32] {
        let mut value = [0u8; 32];
        value[0] = 7;
        value
    }

    #[test]
    fn plan_digest_includes_the_fixed_domain_prefix() {
        let payload = b"uniform";
        let mut hasher = sha2::Sha256::new();
        hasher.update(b"zotero-mcp.sync-plan.v1\0");
        hasher.update(payload);
        let expected: [u8; 32] = hasher.finalize().into();
        assert_eq!(plan_digest(payload), expected);
    }

    #[test]
    fn plan_construction_sorts_points_deterministically() {
        let first = fixture_point("ABCD1234", 0, "content", "dense");
        let second = fixture_point("ABCD1234", 1, "content", "dense");
        let plan_a = VectorSyncPlan::build(
            Uuid::nil(),
            library(),
            "ZPARENT1".to_owned(),
            "ABCD1234".to_owned(),
            collection_selection(),
            1,
            1,
            digest(),
            vec![point(&first), point(&second)],
            vec![],
            vec![],
        )
        .expect("plan");
        let plan_b = VectorSyncPlan::build(
            Uuid::nil(),
            library(),
            "ZPARENT1".to_owned(),
            "ABCD1234".to_owned(),
            collection_selection(),
            1,
            1,
            digest(),
            vec![point(&second), point(&first)],
            vec![],
            vec![],
        )
        .expect("plan");
        // identical input order iterations produce identical sorted plans
        assert_eq!(plan_a.desired_points[0].inputs, plan_b.desired_points[0].inputs);
        assert_eq!(plan_a.desired_points[1].inputs, plan_b.desired_points[1].inputs);
        // sorting follows the derived point uuid bytes
        let uuids: Vec<Uuid> = plan_a.desired_points.iter().map(|p| p.inputs.point_uuid().expect("uuid")).collect();
        assert!(uuids.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;

    use crate::semantic::point_identity::PointIdentityInputs;
    use crate::semantic::provider::ProviderId;
    use crate::zotero::indexing_source::AttachmentFreshnessIdentity;

    fn library() -> LibraryIdentity {
        LibraryIdentity::new(LibraryType::Users, 42)
    }

    fn collection_selection() -> CollectionSelection {
        CollectionSelection {
            logical_key: "papers".to_owned(),
            qdrant_name: "papers-default".to_owned(),
        }
    }

    fn plan_fixture() -> (VectorSyncPlan, UuidPointKeys) {
        let freshness_a = AttachmentFreshnessIdentity::new(library(), "ABCD1234", "Report.pdf", None, None, None)
            .expect("freshness a");
        let freshness_b = AttachmentFreshnessIdentity::new(library(), "EFGH5678", "Other.pdf", None, None, None)
            .expect("freshness b");
        let inputs_a = PointIdentityInputs::new(
            library(),
            "ZPARENT1",
            "ABCD1234",
            freshness_a,
            ProviderId::Mineru,
            "extraction-1",
            "doc-1",
            "native",
            "cfg-1",
            0,
        )
        .expect("inputs a");
        let inputs_b = PointIdentityInputs::new(
            library(),
            "ZPARENT1",
            "EFGH5678",
            freshness_b,
            ProviderId::Mineru,
            "extraction-1",
            "doc-2",
            "native",
            "cfg-1",
            1,
        )
        .expect("inputs b");
        let uuid_a = inputs_a.point_uuid().expect("uuid a");
        let uuid_b = inputs_b.point_uuid().expect("uuid b");
        let desired = vec![DesiredPoint {
            inputs: inputs_a,
            payload: serde_json::json!({}),
            vectors: vec![DesiredVectorMembership {
                name: "content".to_owned(),
                embedding_profile: "dense".to_owned(),
                embedding_profile_digest: [5; 32],
                payload_path: "chunk.content".to_owned(),
                input: "example".to_owned(),
                input_digest: Sha256::digest(b"example").into(),
            }],
        }];
        let plan = VectorSyncPlan::build(
            Uuid::nil(),
            library(),
            "ZPARENT1".to_owned(),
            "ABCD1234".to_owned(),
            collection_selection(),
            1,
            1,
            [7u8; 32],
            desired,
            vec![PriorMembership {
                point_uuid: uuid_b,
                vector_name: "legacy".to_owned(),
            }],
            vec![],
        )
        .expect("plan");
        (
            plan,
            UuidPointKeys {
                uuid_a,
                uuid_b,
            },
        )
    }

    struct UuidPointKeys {
        uuid_a: Uuid,
        uuid_b: Uuid,
    }

    fn confirmation(plan: &VectorSyncPlan) -> ConfirmedVectorSync {
        ConfirmedVectorSync {
            job_id: plan.job_id,
            library_type: plan.library.library_type,
            library_id: plan.library.library_id,
            parent_key: plan.parent_key.clone(),
            attachment_key: plan.attachment_key.clone(),
            logical_collection: plan.logical_collection.clone(),
            qdrant_collection: plan.qdrant_collection.clone(),
            target_generation: plan.target_generation,
            schema_generation: plan.schema_generation,
            schema_digest: plan.schema_digest,
            plan_digest: plan.digest().expect("digest"),
            resulting_memberships: plan.expected_memberships().expect("complete result"),
        }
    }

    fn membership(point_uuid: Uuid, vector_name: &str) -> PriorMembership {
        PriorMembership {
            point_uuid,
            vector_name: vector_name.to_owned(),
        }
    }

    #[test]
    fn identical_confirmation_accepts_desired_and_retained_pairs() {
        let (plan, keys) = plan_fixture();
        let mut confirmation = confirmation(&plan);
        // desired (uuid_a, content) + retained prior pair (uuid_b, legacy)
        confirmation.resulting_memberships =
            vec![membership(keys.uuid_a, "content"), membership(keys.uuid_b, "legacy")];
        assert!(confirmation.validate_against(&plan).is_ok());
    }

    #[test]
    fn retained_point_with_different_vector_is_foreign() {
        let (plan, keys) = plan_fixture();
        let mut confirmation = confirmation(&plan);
        confirmation.resulting_memberships = vec![membership(keys.uuid_b, "content")];
        assert!(matches!(confirmation.validate_against(&plan), Err(PlanContractError::ForeignMembership { .. })));
    }

    #[test]
    fn unknown_point_uuid_is_foreign() {
        let (plan, _) = plan_fixture();
        let mut confirmation = confirmation(&plan);
        confirmation.resulting_memberships = vec![membership(Uuid::new_v4(), "content")];
        assert!(matches!(confirmation.validate_against(&plan), Err(PlanContractError::ForeignMembership { .. })));
    }

    #[test]
    fn duplicate_resulting_memberships_are_rejected() {
        let (plan, keys) = plan_fixture();
        let mut confirmation = confirmation(&plan);
        confirmation.resulting_memberships =
            vec![membership(keys.uuid_a, "content"), membership(keys.uuid_a, "content")];
        assert!(matches!(
            confirmation.validate_against(&plan),
            Err(PlanContractError::DuplicatePriorMembership { .. })
        ));
    }

    #[test]
    fn stale_confirmation_fields_are_reported() {
        let (plan, _) = plan_fixture();
        let mut stale = confirmation(&plan);
        stale.target_generation += 1;
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "target_generation"
            })
        ));
        let mut stale = confirmation(&plan);
        stale.schema_digest = [0; 32];
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "schema_digest"
            })
        ));
        // stale digest
        let mut stale = confirmation(&plan);
        stale.plan_digest = [0u8; 32];
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "plan_digest"
            })
        ));
        // stale schema generation
        let mut stale = confirmation(&plan);
        stale.schema_generation += 1;
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "schema_generation"
            })
        ));
        // stale job id
        let mut stale = confirmation(&plan);
        stale.job_id = Uuid::new_v4();
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "job_id"
            })
        ));
        // stale collection binding
        let mut stale = confirmation(&plan);
        stale.qdrant_collection = "other".to_owned();
        assert!(matches!(
            stale.validate_against(&plan),
            Err(PlanContractError::StaleConfirmation {
                field: "qdrant_collection"
            })
        ));
    }

    #[test]
    fn plan_build_rejects_duplicate_points_memberships_priors_and_deletions() {
        let (plan, keys) = plan_fixture();
        // duplicate prior
        let duplicated_prior = vec![
            PriorMembership {
                point_uuid: keys.uuid_b,
                vector_name: "legacy".to_owned(),
            },
            PriorMembership {
                point_uuid: keys.uuid_b,
                vector_name: "legacy".to_owned(),
            },
        ];
        assert!(
            VectorSyncPlan::build(
                plan.job_id,
                library(),
                plan.parent_key.clone(),
                plan.attachment_key.clone(),
                collection_selection(),
                1,
                1,
                [7u8; 32],
                vec![],
                duplicated_prior,
                vec![],
            )
            .is_err()
        );
        // deletion of an unknown uuid
        let unknown_deletion = vec![PointDeletion {
            point_uuid: Uuid::new_v4(),
            vector_name: None,
        }];
        assert!(
            VectorSyncPlan::build(
                plan.job_id,
                library(),
                plan.parent_key.clone(),
                plan.attachment_key.clone(),
                collection_selection(),
                1,
                1,
                [7u8; 32],
                vec![],
                vec![],
                unknown_deletion,
            )
            .is_err()
        );
        // duplicate deletions
        let duplicated_deletion = vec![
            PointDeletion {
                point_uuid: keys.uuid_b,
                vector_name: None,
            },
            PointDeletion {
                point_uuid: keys.uuid_b,
                vector_name: None,
            },
        ];
        assert!(
            VectorSyncPlan::build(
                plan.job_id,
                library(),
                plan.parent_key.clone(),
                plan.attachment_key.clone(),
                collection_selection(),
                1,
                1,
                [7u8; 32],
                vec![],
                vec![],
                duplicated_deletion,
            )
            .is_err()
        );
    }

    #[test]
    fn immutable_snapshots_roundtrip_with_complete_inputs_and_validated_identities() {
        let (plan, _) = plan_fixture();
        let snapshot = plan.snapshot().expect("snapshot");
        assert_eq!(VectorSyncPlan::from_snapshot(&snapshot).expect("validated replay"), plan);
        assert_eq!(
            VectorSyncPlan::from_snapshot(&snapshot).expect("replay").desired_points[0].vectors[0].input,
            "example"
        );
        assert!(
            VectorSyncPlan::from_snapshot(&format!(" {snapshot}")).is_err(),
            "noncanonical bytes cannot be replayed as a different digest"
        );
        let mut value: serde_json::Value = serde_json::from_str(&snapshot).expect("JSON");
        value["desired_points"][0]["inputs"]["freshness"]["filename"] = serde_json::json!("cafe\u{301}.pdf");
        assert!(
            VectorSyncPlan::from_snapshot(&canonical_json(&value).expect("canonical JSON")).is_err(),
            "NFC validation cannot be bypassed by snapshots"
        );
        let mut value: serde_json::Value = serde_json::from_str(&snapshot).expect("JSON");
        value["desired_points"][0]["inputs"]["freshness"]["library"]["library_id"] = serde_json::json!(999);
        assert!(
            VectorSyncPlan::from_snapshot(&canonical_json(&value).expect("JSON")).is_err(),
            "freshness and point library must agree"
        );
        let mut value: serde_json::Value = serde_json::from_str(&snapshot).expect("JSON");
        value["target_generation"] = serde_json::json!(0);
        assert!(VectorSyncPlan::from_snapshot(&canonical_json(&value).expect("JSON")).is_err());
        let mut value: serde_json::Value = serde_json::from_str(&snapshot).expect("JSON");
        value.as_object_mut().expect("object").remove("target_generation");
        assert!(VectorSyncPlan::from_snapshot(&canonical_json(&value).expect("JSON")).is_err());
    }

    #[test]
    fn confirmations_cannot_omit_desired_or_resurrect_deleted_memberships() {
        let (mut plan, keys) = plan_fixture();
        let mut incomplete = confirmation(&plan);
        incomplete.resulting_memberships.clear();
        assert!(matches!(incomplete.validate_against(&plan), Err(PlanContractError::IncompleteConfirmation)));
        plan.deletions.push(PointDeletion {
            point_uuid: keys.uuid_b,
            vector_name: None,
        });
        let complete = confirmation(&plan);
        assert_eq!(complete.resulting_memberships, vec![membership(keys.uuid_a, "content")]);
        assert!(complete.validate_against(&plan).is_ok());
        let mut resurrected = complete;
        resurrected.resulting_memberships.push(membership(keys.uuid_b, "legacy"));
        assert!(matches!(resurrected.validate_against(&plan), Err(PlanContractError::IncompleteConfirmation)));
    }

    #[test]
    fn input_bytes_and_digests_are_validated_at_construction_and_replay() {
        let (mut plan, _) = plan_fixture();
        let mut snapshot: serde_json::Value = serde_json::from_str(&plan.snapshot().expect("snapshot")).expect("JSON");
        snapshot["desired_points"][0]["vectors"][0]["input"] = serde_json::json!("different input bytes");
        assert!(VectorSyncPlan::from_snapshot(&canonical_json(&snapshot).expect("canonical JSON")).is_err());
        plan.desired_points[0].vectors[0].input = "different input bytes".into();
        let rebuilt = VectorSyncPlan::build(
            plan.job_id,
            plan.library,
            plan.parent_key,
            plan.attachment_key,
            collection_selection(),
            plan.target_generation,
            plan.schema_generation,
            plan.schema_digest,
            plan.desired_points,
            plan.prior_memberships,
            plan.deletions,
        );
        assert!(matches!(rebuilt, Err(PlanContractError::InputDigestMismatch { .. })));
    }

    #[test]
    fn foreign_target_points_and_contradictory_deletions_are_rejected() {
        let (plan, keys) = plan_fixture();
        let contradictory = VectorSyncPlan::build(
            plan.job_id,
            plan.library,
            plan.parent_key.clone(),
            plan.attachment_key.clone(),
            collection_selection(),
            plan.target_generation,
            plan.schema_generation,
            plan.schema_digest,
            plan.desired_points.clone(),
            plan.prior_memberships.clone(),
            vec![PointDeletion {
                point_uuid: keys.uuid_a,
                vector_name: None,
            }],
        );
        assert!(matches!(contradictory, Err(PlanContractError::ConflictingDeletion { .. })));
        let foreign = VectorSyncPlan::build(
            plan.job_id,
            plan.library,
            "PARENT02".into(),
            plan.attachment_key.clone(),
            collection_selection(),
            plan.target_generation,
            plan.schema_generation,
            plan.schema_digest,
            plan.desired_points,
            plan.prior_memberships,
            vec![],
        );
        assert!(matches!(foreign, Err(PlanContractError::ForeignPoint { .. })));
    }
}
