//! Bounded internal Zotero module.
//!
//! ## Ownership
//!
//! This private module owns all Zotero interaction: generated-SDK inclusion,
//! request construction, request policy, typed transport wrappers, verification,
//! backend selection, and the generic service implementation. The module root
//! (`mod.rs`) provides the **only** `pub(crate)` Zotero surface; all
//! implementation submodules remain private to the crate.
//!
//! It provides a curated capability facade: consumers (`delivery::mcp::tools`,
//! `indexing`) depend on concrete [`contracts`], capability methods, and the
//! selected read/write facades — never on generated SDK types, raw clients,
//! request builders, policy objects, or generic service internals.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! - Reads: local API (primary), web API (fallback).
//! - Writes: web API only.
//!
//! See `ARCHITECTURE.md` invariant #3.
//!
//! ## Dependency rule
//!
//! This module SHALL NOT import MCP routers or MCP request/response models. It
//! owns the generated SDK (`generated`) and maps SDK responses to domain
//! contracts (`contracts`) before they leave `zotero`.

pub(crate) mod client;
pub(crate) mod contracts;
pub(crate) mod driver;
pub(crate) mod generated;
pub(crate) mod indexing;
pub(crate) mod indexing_service;
pub(crate) mod indexing_source;
mod payload_fields;
pub(crate) mod service;

#[cfg(test)]
pub(crate) mod test_fixtures;

#[cfg(test)]
mod boundary_tests;

// ---------------------------------------------------------------------------
// Curated facade re-exports
// ---------------------------------------------------------------------------
//
// Only concrete contracts, capability methods/facades, outcomes, and domain
// errors cross this surface. Generated SDK types, request builders, policy
// objects, local/remote client types, state markers, and generic service
// internals are NOT re-exported here.

// Contract types (DTOs, options, outcomes, errors).
//
// Re-exported items form the curated boundary that future consumers (`indexing`)
// will depend on. They are a deliberate API surface, so unused-by-current-code
// re-exports are suppressed here rather than flagged as accidental imports.
#[allow(unused_imports)]
pub(crate) use contracts::{
    AttachmentOperation, AttachmentSelectionMode, Collection, CollectionListParams, CollectionOperation,
    FulltextContent, FulltextMode, Item, ItemBundle, ItemOperation, PartialFailure, PatchChanges, ReadError, Relation,
    SearchParams, Tag, TagListParams, VersionedResponse, WriteConflict, WriteError, WriteOptions, WriteOutcome,
    WriteOutcomeStatus, WriteResult, decode_cursor, encode_cursor,
};

// Driver / selection surface.
#[allow(unused_imports)]
pub(crate) use driver::{DriverError, LibraryIdentity, SelectedReadService, TransportEnablement, ZoteroDriver};

// Curated indexing-source records and the SDK-backed read capability
// (`zotero-indexing-source-contract`; consumed by semantic orchestration).
#[allow(unused_imports)]
pub(crate) use indexing::{IndexingReconciliationSource, IndexingSource};
#[allow(unused_imports)]
pub(crate) use indexing_service::{
    AttachmentMetadataResolution, ChangedCollection, ChangedItem, ChangedVersion, DeletedKeys,
    ReconciliationObservations, VersionObservations,
};
#[allow(unused_imports)]
pub(crate) use indexing_service::{IndexingSourceError, IndexingSourceReads};
#[allow(unused_imports)]
pub(crate) use indexing_source::{
    AttachmentFreshnessIdentity, AttachmentMediaType, AttachmentPayloadFields, AttachmentSource, CollectionMembership,
    CuratedCreator, CuratedLink, CuratedTag, FreshnessContractError, ItemSelector, LibraryType, ObjectVersion,
    ObservationSource, ParentPayloadFields, ResolvedAttachmentMetadata, ResolvedAttachmentTarget, ResolvedParentItem,
    ServerId, SourceOutcome, TitleSelector, ZoteroObservationIdentity,
};

// The MCP `LibraryIdentity` above is its serialized context envelope. This
// alias exposes the canonical numeric identity used by semantic indexing
// without conflating the two contracts.
#[allow(unused_imports)]
pub(crate) use indexing_source::LibraryIdentity as IndexingLibraryIdentity;
