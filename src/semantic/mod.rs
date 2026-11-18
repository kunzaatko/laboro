//! Semantic indexing and retrieval contracts.
//!
//! This is the root library module for all semantic indexing functionality. It
//! owns the shared chunk, grounding-value, payload-part, and provenance
//! contracts, the extraction provider boundary, artifact retention/cache, and
//! the deterministic point-identity/payload materialization boundary. Durable
//! indexing state, retrieval, and orchestration arrive in later phases.
//!
//! ## Ownership
//!
//! - [`chunking`] — the common semantic chunk-contract module: canonical
//!   grounding value types, the [`Chunker`] trait, and the chunker
//!   identity/configuration fingerprint.
//! - [`provenance`] — the nested provenance model: shared content provenance,
//!   extraction provenance, provider-local `ChunkProvenance<T>` composition, and
//!   the closed persisted provider-provenance union.
//! - [`extraction`] — the extraction integration boundary: [`ExtractionResult`],
//!   the [`ProviderArtifactBundle`] retention contract, and concrete providers
//!   (each owning its document, chunker, and provenance).
//! - [`payload`] / [`zotero_payload`] — the multiform Qdrant payload
//!   composition boundary: provider-owned JSON fragments under the three
//!   reserved roots (`zotero.parent_item`, `zotero.attachment`, `chunk`)
//!   plus provider-advertised field-index declarations.
//!
//! ## Provider isolation (ARCHITECTURAL INVARIANT)
//!
//! Generic semantic modules **must not** depend on provider-specific types.
//! MinerU, the first provider, lives below [`extraction::mineru`] and never
//! leaks its types into [`chunking`] or future storage/retrieval modules. Each
//! provider owns its concrete document, chunker, and provenance model; shared
//! contracts exist only where all providers converge before persistence and
//! retrieval. The single deliberate exception is the closed
//! [`PersistedProviderProvenance`] union in [`provenance`], which must enumerate
//! every built-in provider.
//!
//! ## V1 has no shared provider-neutral Document
//!
//! Per `ocr-chunking-abstractions`/spec.md, V1 SHALL NOT require a shared
//! provider-neutral `Document` projection. Each ContentProvider owns its
//! concrete content type and chunker; there is no compatibility matrix and no
//! generic shared renderer seam.
//!
//! ## Dependency rule (from the `zotero` bounded module)
//!
//! Semantic/ingestion code depends only on the curated `zotero` capability
//! surface (concrete contracts + selected read/write facades), never on
//! generated SDK types, raw clients, request builders, or local/remote
//! transport types. See [`crate::zotero`].

pub(crate) mod cache;
pub(crate) mod chunking;
pub(crate) mod extraction;
pub(crate) mod orchestration;
pub(crate) mod payload;
pub(crate) mod planning;
pub(crate) mod point_identity;
pub(crate) mod provenance;
pub(crate) mod provider;
mod state;
pub(crate) mod storage;
pub(crate) mod zotero_payload;

#[allow(unused_imports)]
pub(crate) use planning::{
    AggregateStatus, CollectionSelection, ConfirmedVectorSync, DesiredPoint, DesiredVectorMembership,
    PlanContractError, PointDeletion, PriorMembership, ReasonCode, SelectorUnion, TargetOutcome, TargetOutcomeKind,
    VectorSyncPlan,
};
#[allow(unused_imports)]
pub(crate) use point_identity::PointIdentityInputs;
#[allow(unused_imports)]
pub(crate) use provider::ProviderId;

// Curated `pub(crate)` re-exports for consumers within the crate. Provider
// types are intentionally NOT re-exported here — they live under `extraction`
// for consumers that select a specific provider.
#[allow(unused_imports)]
pub(crate) use chunking::{BBox, Chunker, ChunkerIdentity, ConfigHash, TextRange};
#[allow(unused_imports)]
pub(crate) use extraction::{ExtractionId, ExtractionResult, ProviderArtifactBundle};
#[allow(unused_imports)]
pub(crate) use payload::{PayloadIndexDeclaration, PayloadPart, PayloadPartProvider, PayloadRoot};
#[allow(unused_imports)]
pub(crate) use provenance::{
    CanonicalProvenance, ChunkProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance,
    ProviderProvenance, SourceTier,
};
