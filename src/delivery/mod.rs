//! Delivery layer: CLI and MCP transport/tool adapters.
//!
//! This internal module is the home for the runtime delivery surface — the CLI
//! command/argument parsing ([`cli`]) with its terminal [`output`] and `index status` report, and the MCP server/transport/tool/model
//! adapters ([`mcp`]). It is deliberately private to the crate (design decision
//! #2): only `main.rs` and the lib facade's narrow public entry points touch it.
//!
//! ## Dependency direction (design decision #3)
//!
//! Delivery adapts shared services. It depends on [`crate::zotero`]'s curated
//! contracts and [`crate::config`] values, but no shared service or
//! integration layer may depend on delivery.

pub(crate) mod cli;
mod completion;
pub(crate) mod mcp;
mod meter;
pub(crate) mod output;
mod review;
mod status;
mod usage;
