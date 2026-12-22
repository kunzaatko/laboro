//! MCP delivery: server construction, tool routing, and request/response models.
//!
//! Owns the MCP transport/server startup ([`server`]), the tool router and
//! handler adaptation ([`tools`]), and the MCP-specific wire models ([`models`]).
//! This sub-hierarchy is the delivery boundary's MCP surface; it adapts shared
//! [`crate::zotero`] services and must not be imported by `zotero`.

mod call_log;
pub(crate) mod models;
pub(crate) mod reading;
pub(crate) mod resources;
mod scope;
pub(crate) mod server;
pub(crate) mod summary;
pub(crate) mod tools;

// Narrow internal re-exports so entry points (the binary, the lib facade) can
// reach the MCP server without coupling to the submodule layout.
pub(crate) use server::serve;
pub use tools::LaboroServer;
