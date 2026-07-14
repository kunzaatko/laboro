//! Library facade for the `zotero-mcp` crate.
//!
//! This crate provides the Zotero MCP server and RAG indexing pipeline. The
//! main binary entry point is in `src/main.rs`; this lib target exists so that
//! the `zotero-mcp-tests` workspace member can depend on the crate via a path
//! dependency and access the shared Zotero service layer.
//!
//! Only the modules needed by the tests workspace member are declared here.
//! The binary target (`src/main.rs`) declares the full module tree including
//! CLI, MCP server, and indexing pipeline modules that are not part of the
//! library's public surface.

/// Zotero integration layer: config, generated web client, shared helpers.
///
/// Exposed so the tests workspace member can construct [`ZoteroConfig`] from
/// environment variables and build local/web clients for fixture management
/// and read integration tests.
pub mod integrations;

/// Shared Zotero read service — routes reads through the local API.
///
/// Exposed so the tests workspace member can construct a read service and
/// validate the local read path against seeded fixtures.
pub mod zotero_read_service;

/// Shared Zotero write service — routes writes through the web API.
///
/// Exposed so the tests workspace member can use the write service for fixture
/// lifecycle management (create/delete items) if needed.
pub mod zotero_write_service;
