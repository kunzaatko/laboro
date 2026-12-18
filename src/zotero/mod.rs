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
//! - Writes: local API when it can write and is authorised, else web API; chosen once per
//!   operation before its first write ([`driver::ZoteroDriver::write_service`]).
//!
//! See `ARCHITECTURE.md` invariant 8.
//!
//! ## Dependency rule
//!
//! This module SHALL NOT import MCP routers or MCP request/response models. It
//! owns the generated SDK (`generated`) and maps SDK responses to domain
//! contracts (`contracts`) before they leave `zotero`.

pub(crate) mod client;
pub(crate) mod config;
pub(crate) mod contracts;
pub(crate) mod driver;
pub(crate) mod generated;
pub(crate) mod indexing;
pub(crate) mod indexing_service;
pub(crate) mod indexing_source;
pub(crate) mod item_schema;
pub(crate) mod listing;
pub(crate) mod local_write;
pub(crate) mod service;
pub(crate) mod translation;
pub(crate) mod transport;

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
pub(crate) use contracts::{
    AttachmentOperation, AttachmentSelectionMode, Collection, CollectionListParams, CollectionOperation, FulltextMode,
    Item, ItemBundle, ItemOperation, PartialFailure, ReadError, SearchParams, Tag, TagListParams, WriteOptions,
    WriteOutcome, WriteOutcomeStatus, decode_cursor, encode_cursor,
};

// Driver / selection surface.
pub(crate) use driver::{LibraryIdentity, TransportEnablement, ZoteroDriver};

// Curated indexing-source records and the SDK-backed read capability
// (`zotero-indexing-source-contract`; consumed by semantic orchestration).

// The MCP `LibraryIdentity` above is its serialized context envelope. This
// alias exposes the canonical numeric identity used by semantic indexing
// without conflating the two contracts.
