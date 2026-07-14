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
// Reruns only when the OpenAPI schema changes (cargo:rerun-if-changed).

use openapiv3::OpenAPI;
use progenitor::{GenerationSettings, Generator, InterfaceStyle, TagStyle};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=openapi/zotero-web-api.json");

    let spec_path = "openapi/zotero-web-api.json";
    let schema_content =
        std::fs::read_to_string(spec_path).map_err(|e| format!("failed to read OpenAPI schema: {e}"))?;
    let schema: serde_json::Value =
        serde_json::from_str(&schema_content).map_err(|e| format!("failed to parse JSON: {e}"))?;
    let spec: OpenAPI = serde_json::from_value(schema).map_err(|e| format!("failed to parse OpenAPI spec: {e}"))?;

    let mut settings = GenerationSettings::default();
    settings.with_interface(InterfaceStyle::Builder).with_tag(TagStyle::Merged).with_derive("Clone");
    // NOTE: schemars::JsonSchema derive was considered but omitted because
    // chrono 0.4.45 does not support schemars integration, causing a build
    // error on generated types containing chrono::DateTime fields. Add when
    // chrono gains a schemars feature or the dependency tree aligns.

    let mut generator = Generator::new(&settings);
    let tokens =
        generator.generate_tokens(&spec).map_err(|e| format!("failed to generate progenitor client tokens: {e}"))?;

    // Parse the token stream into a syn file for pretty-printing.
    let syntax = syn::parse2(tokens).map_err(|e| format!("failed to parse generated tokens: {e}"))?;
    let output = prettyplease::unparse(&syntax);

    let out_dir = std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR not set: {e}"))?;
    let dest = std::path::Path::new(&out_dir).join("codegen.rs");
    std::fs::write(&dest, output).map_err(|e| format!("failed to write generated client code: {e}"))?;

    Ok(())
}
