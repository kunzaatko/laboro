#![allow(dead_code)]

//! Zotero Web API client generated from the OpenAPI schema.
//!
//! This module is produced by the `progenitor::generate_api!` macro, which
//! reads `openapi/zotero-web-api.json` (OpenAPI 3.0.3) at compile time and
//! emits a type-safe [`Client`] plus a [`types`] module containing all
//! request/response structs.
//!
//! ## Role in the routing boundary
//!
//! The web API (`https://api.zotero.org`) is used for:
//! - **Writes**: PATCH (partial updates), POST (create), PUT (full replace),
//!   DELETE — all require a `Zotero-API-Key` header.
//! - **Read fallback**: when the local API is unavailable, reads can fall back
//!   to the web API.
//!
//! The local API is the primary read path — see [`super::zotero_local`].
//!
//! ## Generated types reuse
//!
//! The [`types`] module is `pub(crate)`-re-exported so that the hand-written
//! [`super::ZoteroLocalClient`] can deserialize local API responses into the
//! same structs the web client uses (the local and web APIs share identical
//! JSON shapes for read responses).

// Generated Zotero web API client and types.
//
// The client is generated at build time by `build.rs` (using progenitor's
// `Generator`) into `OUT_DIR/codegen.rs`, then included here. This replaces
// the inline `progenitor::generate_api!` macro so that the generated code is
// visible to tooling (rust-analyzer, clippy, etc.) and recompiled only when
// the OpenAPI schema changes.
include!(concat!(env!("OUT_DIR"), "/codegen.rs"));
