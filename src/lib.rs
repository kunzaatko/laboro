//! Library facade for the `zotero-mcp` crate.
//!
//! This crate provides the Zotero MCP server and RAG indexing pipeline. The
//! main binary entry point is in `src/main.rs`; this lib target exists so that
//! the `zotero-mcp-tests` workspace member can depend on the crate via a path
//! dependency and access a narrow test-support surface.
//!
//! ## Public API surface
//!
//! The public API is intentionally small (per `ARCHITECTURE.md`): only the
//! [`test_support`] module is exposed, re-exporting the minimal types the tests
//! workspace member needs for fixture management and integration tests.
//! The internal modules ([`integrations`], [`zotero_read_service`],
//! [`zotero_write_service`]) are private to the lib crate; their types are
//! re-exported through [`test_support`] for the `zotero-mcp-tests` member.

mod integrations;
mod library_tools;
pub mod mcp_server;
mod zotero_client;
mod zotero_driver;
mod zotero_read_service;
mod zotero_service;
mod zotero_write_service;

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
    pub use crate::integrations::zotero_web;
    pub use crate::zotero_client::{
        Client, ClientPolicies, ClientPolicy, RequestClass, Source, local_policy, remote_policy,
    };
    pub use crate::zotero_driver::{
        Authenticated, LocalClient, ReadCapable, RemoteClient, SelectedReadService, TransportEnablement, WriteCapable,
        ZoteroDriver,
    };
    pub use crate::zotero_read_service::{ReadError, VersionedResponse};
    pub use crate::zotero_service::ZoteroService;
    pub use crate::zotero_write_service::{WriteError, WriteOutcome, WriteResult};
}
