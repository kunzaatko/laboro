#![allow(dead_code)]
#![allow(unused_imports)]

//! Zotero Web API client generated from the OpenAPI schema.
//!
//! This module is produced by `build.rs` using progenitor's
//! [`GenerationSettings`][progenitor::GenerationSettings] with the
//! [`InterfaceStyle::Builder`][progenitor::InterfaceStyle] and
//! [`TagStyle::Merged`][progenitor::TagStyle] settings. The build script
//! reads `openapi/zotero-web-api.json` (OpenAPI 3.0.3) at compile time and
//! emits a type-safe [`Client`] plus a [`types`] module containing all
//! request/response structs. The generated code is written to
//! `OUT_DIR/codegen.rs` and included here via `include!`.
//!
//! ## Role in the routing boundary
//!
//! The web API (`https://api.zotero.org`) is used for:
//! - **Writes**: PATCH (partial updates), POST (create), PUT (full replace),
//!   DELETE — all require a `Zotero-API-Key` header.
//! - **Read fallback**: when the local API is unavailable, reads can fall back
//!   to the web API.
//!
//! The local API is the primary read path. The same generated `Client` type
//! is used for both paths — the routing boundary is enforced by the base URL
//! passed to `Client::new` (local URL for reads, web URL for writes).
//!
//! ## Generated types reuse
//!
//! The [`types`] module is `pub(crate)`-re-exported so that both the read
//! service and write service can deserialize responses into the same structs
//! (the local and web APIs share identical JSON shapes for read responses).

// Generated Zotero web API client and types.
//
// The client is generated at build time by `build.rs` (using progenitor's
// `Generator`) into `OUT_DIR/codegen.rs`, then included here. This replaces
// the inline `progenitor::generate_api!` macro so that the generated code is
// visible to tooling (rust-analyzer, clippy, etc.) and recompiled only when
// the OpenAPI schema changes.
include!(concat!(env!("OUT_DIR"), "/codegen.rs"));
