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
//! workspace member needs for fixture management and read integration tests.
//! The internal modules ([`integrations`], [`zotero_read_service`]) are private
//! to the lib crate. The write service will be exposed in task 4.6/4.7 when
//! write integration tests need it.

mod integrations;
mod zotero_read_service;

/// Narrow re-exports for the `zotero-mcp-tests` workspace member.
///
/// This module exposes only the types the tests member needs for read-fixture
/// management and read integration tests. Internal module structure is not
/// exposed — the tests member imports from `test_support` rather than from
/// the internal modules directly.
///
/// ## What's exposed
///
/// - [`ZoteroConfig`] — configuration loaded from environment variables
/// - [`ZoteroApiError`] — integration-layer error type
/// - [`zotero_web`] — progenitor-generated web client and types
/// - [`parse_library_type`] — shared library-type parsing helper
/// - [`ZoteroReadService`] — shared read service (local API)
/// - [`ReadError`] — read service error type
/// - [`VersionedResponse`] — read response with version context
pub mod test_support {
    pub use crate::integrations::ZoteroApiError;
    pub use crate::integrations::ZoteroConfig;
    pub use crate::integrations::parse_library_type;
    pub use crate::integrations::zotero_web;
    pub use crate::zotero_read_service::{ReadError, VersionedResponse, ZoteroReadService};
}
