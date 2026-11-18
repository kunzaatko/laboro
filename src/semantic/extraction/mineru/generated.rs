//! Typify-generated MinerU parsing types followed by schema-derived accessors.
//!
//! These are private provider implementation details generated from the
//! version-controlled JSON Schemas under `schemas/mineru/`. The build script
//! uses one composed schema for Typify parsing types and checked accessors.
//! The types are declared `pub` by Typify but this module is private, so they
//! never leak beyond the provider.
//!
//! Generated code refers to `::serde`, `::serde_json`, and `::std`; no extra
//! runtime dependencies beyond the crate's existing `serde`/`serde_json` are
//! required for these types.

#![allow(dead_code, reason = "Generated type usage depends on the composed schema and compiler analysis")]
#![allow(clippy::all)]

include!(concat!(env!("OUT_DIR"), "/content_list_v2.rs"));
include!(concat!(env!("OUT_DIR"), "/mineru_access.rs"));
