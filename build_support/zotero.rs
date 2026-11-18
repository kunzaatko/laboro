// Zotero web API client generation.
//
// Uses progenitor's `GenerationSettings` to produce a builder-pattern client
// (`InterfaceStyle::Builder`, `TagStyle::Merged`) with `Clone` and
// `schemars::JsonSchema` derives on generated types. Item and collection DTOs
// additionally support Rust construction defaults; required wire fields remain
// required by their generated Serde implementations.
//
// The generated client is written to `OUT_DIR/codegen.rs` and included via
// `include!(concat!(env!("OUT_DIR"), "/codegen.rs"))` in
// `src/integrations/zotero_web.rs`. The strongly-typed `httpmock` helpers are
// written to `OUT_DIR/httpmock.rs` and included in a `#[cfg(test)]` module.

use std::fs;
use std::path::Path;

use openapiv3::OpenAPI;
use progenitor::{GenerationSettings, Generator, InterfaceStyle, TagStyle};

use crate::build_support::BuildResult;
use crate::build_support::output::write_generated_file;

/// Path of the OpenAPI schema, relative to the repository root.
pub(crate) const ZOTERO_WEB_API_SCHEMA_FILE: &str = "openapi/zotero-web-api.json";

/// Path of the generated client module, used as the `crate_path` for the
/// generated `httpmock` helpers so they reference the correct types.
const GENERATED_CLIENT_CRATE_PATH: &str = "crate::zotero::generated::zotero_web";

/// The Progenitor settings shared by the client and the `httpmock` generators.
fn generation_settings() -> GenerationSettings {
    let mut settings = GenerationSettings::default();
    settings
        .with_interface(InterfaceStyle::Builder)
        .with_tag(TagStyle::Merged)
        .with_derive("Clone")
        .with_derive("schemars::JsonSchema");
    let mut defaults = progenitor::TypePatch::default();
    defaults.with_derive("Default");
    for name in ["ItemData", "ReadItemData", "Item", "CollectionData", "Collection"] {
        settings.with_patch(name, &defaults);
    }
    settings
}

/// Read and parse the Zotero web API OpenAPI schema.
pub(crate) fn load_document(spec_path: &Path) -> BuildResult<serde_json::Value> {
    let schema_content = fs::read_to_string(spec_path).map_err(|e| format!("failed to read OpenAPI schema: {e}"))?;
    eprintln!("[INFO] Schema size: {} bytes", schema_content.len());

    let schema: serde_json::Value =
        serde_json::from_str(&schema_content).map_err(|e| format!("failed to parse JSON: {e}"))?;
    Ok(schema)
}

/// Generate the builder-pattern client into `dest`.
///
/// Uses a fresh `Generator` so repeated calls never share type-space state.
pub(crate) fn generate_client(spec: &OpenAPI, dest: &Path) -> BuildResult<()> {
    let settings = generation_settings();
    let mut generator = Generator::new(&settings);

    let start = std::time::Instant::now();
    let tokens =
        generator.generate_tokens(spec).map_err(|e| format!("failed to generate progenitor client tokens: {e}"))?;
    eprintln!("[INFO] Code generation took: {:?}", start.elapsed());

    let syntax = syn::parse2(tokens).map_err(|e| format!("failed to parse generated tokens: {e}"))?;
    write_generated_file(syntax, dest, "generated client code")
}

/// Generate the strongly-typed `httpmock` helpers into `dest`.
///
/// Progenitor can generate helpers that wrap `httpmock::When` / `httpmock::Then`
/// for each OpenAPI operation, letting unit tests mock the generated client
/// without live HTTP (design decision: "Use Progenitor-generated HTTP mocks for
/// client-level unit tests").
///
/// A fresh `Generator` is used because `generate_tokens` mutates internal
/// type-space state; reusing it for `httpmock` would duplicate type
/// registrations.
pub(crate) fn generate_httpmock(spec: &OpenAPI, dest: &Path) -> BuildResult<()> {
    let settings = generation_settings();
    let mut generator = Generator::new(&settings);
    let tokens = generator
        .httpmock(spec, GENERATED_CLIENT_CRATE_PATH)
        .map_err(|e| format!("failed to generate httpmock helpers: {e}"))?;
    let syntax = syn::parse2(tokens).map_err(|e| format!("failed to parse generated tokens: {e}"))?;
    write_generated_file(syntax, dest, "httpmock helpers")
}
