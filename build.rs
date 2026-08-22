// Build script: generates the Zotero web API client from the OpenAPI schema.
//
// Uses progenitor's `GenerationSettings` to produce a builder-pattern client
// (InterfaceStyle::Builder, TagStyle::Merged) with Clone and
// schemars::JsonSchema derives on generated types.
//
// The generated client is written to `OUT_DIR/codegen.rs` and included via
// `include!(concat!(env!("OUT_DIR"), "/codegen.rs"))` in
// `src/integrations/zotero_web.rs`.
//
// Reruns only when the OpenAPI schema or build.rs changes
// (cargo:rerun-if-changed).

// NOTE on informational messages: Cargo does not support a `cargo::info`
// directive for build scripts. See https://github.com/rust-lang/cargo/issues/7037.
// Until that feature lands, `cargo::warning` is the only built-in channel whose
// output is visible during normal builds. The messages below are therefore
// prefixed with `[INFO]` so it is obvious they are not real warnings.

use std::fs;
use std::path::PathBuf;

use openapiv3::OpenAPI;
use progenitor::{GenerationSettings, Generator, InterfaceStyle, TagStyle};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const ZOTERO_WEB_API_SCHEMA_FILE: &str = "openapi/zotero-web-api.json";

    println!("cargo:rerun-if-changed={}", ZOTERO_WEB_API_SCHEMA_FILE);
    println!("cargo:rerun-if-changed=build.rs");

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR not set: {e}"))?;
    let spec_path = PathBuf::from(&manifest_dir).join(ZOTERO_WEB_API_SCHEMA_FILE);

    // --- Parse the OpenAPI schema --------------------------------------------

    let schema_content = fs::read_to_string(&spec_path).map_err(|e| format!("failed to read OpenAPI schema: {e}"))?;
    eprintln!("[INFO] Schema size: {} bytes", schema_content.len());

    let schema: serde_json::Value =
        serde_json::from_str(&schema_content).map_err(|e| format!("failed to parse JSON: {e}"))?;
    let spec: OpenAPI = serde_json::from_value(schema).map_err(|e| format!("failed to parse OpenAPI spec: {e}"))?;
    eprintln!("[INFO] Parsed OpenAPI spec with {} paths", spec.paths.paths.len());

    // --- Configure and run progenitor ----------------------------------------

    let mut settings = GenerationSettings::default();
    settings
        .with_interface(InterfaceStyle::Builder)
        .with_tag(TagStyle::Merged)
        .with_derive("Clone")
        .with_derive("schemars::JsonSchema");

    let mut generator = Generator::new(&settings);

    let start = std::time::Instant::now();
    let tokens =
        generator.generate_tokens(&spec).map_err(|e| format!("failed to generate progenitor client tokens: {e}"))?;
    eprintln!("[INFO] Code generation took: {:?}", start.elapsed());

    // --- Pretty-print the generated token stream ----------------------------

    let syntax = syn::parse2(tokens).map_err(|e| format!("failed to parse generated tokens: {e}"))?;
    let formatted_code = prettyplease::unparse(&syntax);
    eprintln!("[INFO] Formatted code length: {} chars", formatted_code.len());

    // --- Write to OUT_DIR ----------------------------------------------------

    let out_dir = std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR not set: {e}"))?;
    let dest = PathBuf::from(&out_dir).join("codegen.rs");
    fs::write(&dest, formatted_code).map_err(|e| format!("failed to write generated client code: {e}"))?;
    eprintln!("[INFO] Wrote {}", dest.display());

    // --- Generate httpmock test helpers --------------------------------------
    //
    // Progenitor can generate strongly-typed `httpmock` helpers that wrap
    // `httpmock::When` / `httpmock::Then` for each OpenAPI operation. These
    // let unit tests mock the generated client without live HTTP, keeping
    // tests aligned with the OpenAPI surface (design decision: "Use
    // Progenitor-generated HTTP mocks for client-level unit tests").
    //
    // The output is written to `OUT_DIR/httpmock.rs` and included in a
    // `#[cfg(test)]` module via `include!`. The `crate_path` points at the
    // generated client module so the helpers reference the correct types.
    //
    // A fresh `Generator` is used because `generate_tokens` mutates internal
    // type-space state; reusing it for `httpmock` would duplicate type
    // registrations.
    let mut mock_generator = Generator::new(&settings);
    let mock_tokens = mock_generator
        .httpmock(&spec, "crate::zotero::generated::zotero_web")
        .map_err(|e| format!("failed to generate httpmock helpers: {e}"))?;
    let mock_syntax = syn::parse2(mock_tokens).map_err(|e| format!("failed to parse httpmock tokens: {e}"))?;
    let mock_code = prettyplease::unparse(&mock_syntax);
    let mock_dest = PathBuf::from(&out_dir).join("httpmock.rs");
    fs::write(&mock_dest, &mock_code).map_err(|e| format!("failed to write httpmock helpers: {e}"))?;
    eprintln!("[INFO] Wrote {} ({} chars)", mock_dest.display(), mock_code.len());

    generate_mineru_types()?;

    Ok(())
}

/// Generate private MinerU parsing types with Typify from version-controlled
/// JSON Schemas (task 1.3).
///
/// Each supported schema (`content_list_v2`, and later `middle.json`) is turned
/// into a private Rust module written to `OUT_DIR` and included from the
/// `semantic::extraction::mineru` submodule. Generation reruns when the schema
/// file or this build script changes.
fn generate_mineru_types() -> Result<(), Box<dyn std::error::Error>> {
    use schemars::schema::RootSchema;
    use typify::{TypeSpace, TypeSpaceSettings};

    const SCHEMA_DIR: &str = "schemas/mineru";
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR not set: {e}"))?;
    let out_dir = std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR not set: {e}"))?;

    // (schema file name, output module name, source name for diagnostics).
    let targets: &[(&str, &str)] = &[("content_list_v2.schema.json", "content_list_v2.rs")];

    for (schema_file, out_file) in targets {
        let schema_path = PathBuf::from(&manifest_dir).join(SCHEMA_DIR).join(schema_file);
        println!("cargo:rerun-if-changed={}", schema_path.display());

        let schema_source =
            fs::read_to_string(&schema_path).map_err(|e| format!("failed to read {}: {e}", schema_path.display()))?;
        let root: RootSchema = serde_json::from_str(&schema_source)
            .map_err(|e| format!("invalid JSON Schema {}: {e}", schema_path.display()))?;

        let settings = TypeSpaceSettings::default();
        let mut types = TypeSpace::new(&settings);
        types
            .add_root_schema(root)
            .map_err(|e| format!("failed to generate types from {}: {e}", schema_path.display()))?;

        let code = prettyplease::unparse(
            &syn::parse2::<syn::File>(types.to_stream()).map_err(|e| format!("Typify generated invalid Rust: {e}"))?,
        );

        let dest = PathBuf::from(&out_dir).join(out_file);
        fs::write(&dest, &code).map_err(|e| format!("failed to write {}: {e}", dest.display()))?;
        eprintln!("[INFO] Typify wrote {} ({} chars)", dest.display(), code.len());
    }

    Ok(())
}
