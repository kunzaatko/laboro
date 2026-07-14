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

    Ok(())
}
