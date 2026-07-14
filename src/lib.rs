//! Library facade for the `zotero-mcp` crate.
//!
//! This crate provides the Zotero MCP server and RAG indexing pipeline. The
//! main binary entry point is in `src/main.rs`; this lib target exists so that
//! the `zotero-mcp-tests` workspace member can depend on the crate via a path
//! dependency.
//!
//! Currently the module tree is declared in `src/main.rs` (the binary target).
//! Future tasks will migrate module declarations here as the public API surface
//! needed by the tests member is established.
