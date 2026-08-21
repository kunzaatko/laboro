//! Library facade for the `zotero-mcp` crate.
//!
//! This crate provides the Zotero MCP server and RAG indexing pipeline. The
//! main binary entry point is in `src/main.rs`; this lib target exists so that
//! the `zotero-mcp-tests` workspace member can depend on the crate via a path
//! dependency and access a narrow test-support surface.
//!
//! ## Public API surface
//!
//! The public API is intentionally small (per `ARCHITECTURE.md`): it exposes the
//! [`test_support`] module (re-exporting the minimal types the tests workspace
//! member needs) and a narrow [`mcp_server`] compatibility facade (the server
//! type used by `examples/list_tools.rs`). The internal modules ([`integrations`],
//! [`zotero`], [`delivery`]) are private to the lib crate; their types reach
//! external consumers only through those curated exports.

mod delivery;
mod integrations;
mod semantic;
mod zotero;

/// Narrow public facade for the MCP server surface.
///
/// The delivery implementation lives at the private [`delivery::mcp`] module.
/// This facade re-exports only the curated entry points external consumers need
/// (currently the server type used by `examples/list_tools.rs`); the rest of
/// the delivery surface stays internal.
pub mod mcp_server {
    pub use crate::delivery::mcp::ZoteroMcpServer;
}

#[cfg(test)]
#[path = "httpmock_client_tests.rs"]
mod httpmock_client_tests;

#[cfg(feature = "test-support")]
#[doc(hidden)]
/// Narrow re-exports for the `zotero-mcp-tests` workspace member.
///
/// This module exposes only the types the tests member needs for fixture
/// management and integration tests. Internal module structure is not
/// exposed — the tests member imports from `test_support` rather than from
/// the internal modules directly.
///
/// ## What's exposed
///
/// - [`ZoteroConfig`] — configuration loaded from environment variables
/// - [`ZoteroApiError`] — integration-layer error type
/// - [`zotero_web`] — progenitor-generated web client and types
/// - [`parse_library_type`] — shared library-type parsing helper
/// - [`ZoteroDriver`] / [`SelectedReadService`] — shared driver + selected read facade
/// - [`ReadError`] — read service error type
/// - [`VersionedResponse`] — read response with version context
/// - [`ZoteroService`] / [`RemoteClient`] — shared write-capable service substrate
/// - [`WriteError`] — write service error type (includes `Conflict` variant)
/// - [`WriteResult`] — write response with updated version
pub mod test_support {
    pub use crate::integrations::ZoteroApiError;
    pub use crate::integrations::ZoteroConfig;
    pub use crate::integrations::parse_library_type;
    pub use crate::zotero::client::{
        Client, ClientPolicies, ClientPolicy, RequestClass, Source, local_policy, remote_policy,
    };
    pub use crate::zotero::contracts::{
        AttachmentOperation, CollectionOperation, ItemOperation, WriteError, WriteOptions, WriteOutcome,
        WriteOutcomeStatus, WriteResult,
    };
    pub use crate::zotero::contracts::{ReadError, VersionedResponse};
    pub use crate::zotero::driver::{
        Authenticated, LocalClient, ReadCapable, RemoteClient, SelectedReadService, SelectedWriteService,
        TransportEnablement, WriteCapable, ZoteroDriver,
    };
    pub use crate::zotero::generated::zotero_web;
    pub use crate::zotero::service::ZoteroService;
    pub use serde_json;
}
