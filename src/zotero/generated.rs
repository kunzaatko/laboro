#![allow(dead_code, unused_imports)]

//! Generated Zotero Web API SDK inclusion and private adapters.
//!
//! This module owns the progenitor-generated client and type surface. It is
//! **private** to the [`crate::zotero`] module: generated SDK types are mapped
//! to domain contracts ([`crate::zotero::contracts`]) before they leave
//! `zotero`, and never appear in MCP schemas, indexing contracts, or Qdrant
//! payload contracts.
//!
//! ## Type reuse
//!
//! The [`types`] module is `pub(crate)`-re-exported so internal Zotero code
//! (read/write services) can deserialize responses into the same structs (the
//! local and web APIs share identical JSON shapes for read responses). The
//! routing boundary is enforced by the base URL passed to `Client::new`
//! (local URL for reads, web URL for writes), not by separate client types.
//!
//! ## Role in the routing boundary
//!
//! - **Reads**: local API (`http://localhost:23119/api/`), web API fallback.
//! - **Writes**: web API (`https://api.zotero.org`) only.

pub mod zotero_web {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "generated code")]
    //! Generated Zotero Web API client and types.
    //!
    //! Produced by `build.rs` using progenitor; the client is written to
    //! `OUT_DIR/codegen.rs` and included here so it is visible to tooling and
    //! recompiled only when the OpenAPI schema changes.
    include!(concat!(env!("OUT_DIR"), "/codegen.rs"));
}
