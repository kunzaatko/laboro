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
/// JSON Schemas (task 1.3 / 1.3c).
///
/// For `content_list_v2`, the base schema and the per-type ("content part")
/// schemas derived by `just gen-mineru-content-list` are composed into a single
/// discriminated schema: `MineruElement` becomes a `oneOf` of per-type variants,
/// each requiring `type` constrained to exactly one observed value and carrying
/// the type-specific content shape. The composition is applied atomically with
/// an RFC 6902 JSON Patch (task 1.3c) before Typify runs.
fn generate_mineru_types() -> Result<(), Box<dyn std::error::Error>> {
    use schemars::schema::RootSchema;
    use typify::{TypeSpace, TypeSpaceSettings};

    const SCHEMA_DIR: &str = "schemas/mineru";
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|e| format!("CARGO_MANIFEST_DIR not set: {e}"))?;
    let out_dir = std::env::var("OUT_DIR").map_err(|e| format!("OUT_DIR not set: {e}"))?;

    // Compose the discriminated content_list_v2 schema (base + per-type) into an
    // in-memory document, then generate Rust types from it.
    let schema_dir = PathBuf::from(&manifest_dir).join(SCHEMA_DIR);
    let composed = compose_mineru_content_list_schema(&schema_dir)?;
    println!("cargo:rerun-if-changed={}", schema_dir.join("content_list_v2.schema.json").display());
    for entry in fs::read_dir(schema_dir.join("content"))? {
        let entry = entry?;
        println!("cargo:rerun-if-changed={}", entry.path().display());
    }

    let root: RootSchema = serde_json::from_value(composed)
        .map_err(|e| format!("composed content_list_v2 schema is not a consumable RootSchema: {e}"))?;
    let settings = TypeSpaceSettings::default();
    let mut types = TypeSpace::new(&settings);
    types
        .add_root_schema(root)
        .map_err(|e| format!("failed to generate types from composed content_list_v2 schema: {e}"))?;
    let code = prettyplease::unparse(
        &syn::parse2::<syn::File>(types.to_stream()).map_err(|e| format!("Typify generated invalid Rust: {e}"))?,
    );
    let dest = PathBuf::from(&out_dir).join("content_list_v2.rs");
    fs::write(&dest, &code).map_err(|e| format!("failed to write {}: {e}", dest.display()))?;
    eprintln!("[INFO] Typify wrote {} ({} chars)", dest.display(), code.len());

    Ok(())
}

/// Compose the `content_list_v2` schema: replace `MineruElement` with a `oneOf`
/// of per-type variants using an RFC 6902 JSON Patch.
///
/// Returns the composed in-memory schema; the version-controlled base and per-type
/// schema files are left unchanged.
fn compose_mineru_content_list_schema(
    schema_dir: &std::path::Path,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use serde_json::{Map, Value, json};

    let base_path = schema_dir.join("content_list_v2.schema.json");
    let base: Value = serde_json::from_str(&fs::read_to_string(&base_path)?)
        .map_err(|e| format!("failed to parse {}: {e}", base_path.display()))?;

    let content_dir = schema_dir.join("content");
    let mut type_files: Vec<std::path::PathBuf> = fs::read_dir(&content_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .collect();
    type_files.sort();
    if type_files.is_empty() {
        return Err(
            format!("no per-type schemas under {}; run `just gen-mineru-content-list`", content_dir.display()).into()
        );
    }

    let mut variants: Vec<Value> = Vec::new();
    // Per-type (prefixed) definitions only. The base schema's own merged
    // mixed-shape definitions are discarded to avoid name collisions once the
    // element is replaced by the discriminated union; each per-type schema
    // carries its own (self-contained) copy of any shared leaf types.
    let mut merged_defs: Map<String, Value> = Map::new();

    for file in &type_files {
        let stem = file.file_stem().ok_or("per-type schema without file stem")?.to_string_lossy().into_owned();
        let type_name = stem.trim_end_matches(".schema").to_string();
        let per: Value = serde_json::from_str(&fs::read_to_string(file)?)
            .map_err(|e| format!("failed to parse {}: {e}", file.display()))?;
        let per_defs: Map<String, Value> = per["definitions"].as_object().cloned().unwrap_or_default();

        // The block element is referenced by the per-type schema's root `items.$ref`.
        let elem_name = per["items"]["$ref"]
            .as_str()
            .and_then(|r| r.strip_prefix("#/definitions/"))
            .ok_or_else(|| format!("per-type schema {} has no items.$ref discriminator", file.display()))?
            .to_string();
        let elem = per_defs
            .get(&elem_name)
            .cloned()
            .ok_or_else(|| format!("per-type schema {} references undefined definition {elem_name}", file.display()))?;

        // Collect reachable definitions from this per-type schema, re-keyed with a
        // type prefix so definitions that share a quicktype name (e.g. `Content`)
        // don't collide across variants.
        let mut variant = elem;
        rewrite_and_collect(&mut variant, &per_defs, &type_name, &mut merged_defs)?;

        // Discriminator must be an inline single-value enum so Typify builds an
        // internally-tagged enum and so the composed schema rejects unknown types.
        let discriminator = json!({ "type": "string", "enum": [type_name] });
        variant["properties"]
            .as_object_mut()
            .ok_or("element variant missing properties")?
            .insert("type".to_string(), discriminator);
        variant["title"] = json!(type_name);

        variants.push(variant);
    }

    // Reduce to the object element variants in a single `oneOf`.
    let one_of = Value::Array(variants);
    let replacement = json!({ "oneOf": one_of });

    // The base element (page-array item) is referenced by the base root schema's
    // `items.items.$ref` (quicktype naming may vary); we replace that exact
    // definition rather than hard-coding a name.
    let base_elem = base["items"]["items"]["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/definitions/"))
        .ok_or("base content_list_v2 schema has no items.items.$ref discriminator")?
        .to_string();

    let mut doc = base.clone();
    let mut ops: Vec<json_patch::PatchOperation> = Vec::new();
    // RFC 6902: drop the base merged definitions (replaced by per-type defs), then
    // add the discriminated element and the per-type definitions.
    ops.push(json_patch::PatchOperation::Remove(json_patch::RemoveOperation {
        path: json_ptr("/definitions")?,
    }));
    ops.push(json_patch::PatchOperation::Add(json_patch::AddOperation {
        path: json_ptr("/definitions")?,
        value: Value::Object(merged_defs.clone()),
    }));
    ops.push(json_patch::PatchOperation::Add(json_patch::AddOperation {
        path: json_ptr(&format!("/definitions/{base_elem}"))?,
        value: replacement,
    }));
    json_patch::patch(&mut doc, &ops).map_err(|e| format!("failed to apply RFC 6902 composition patch: {e}"))?;
    Ok(doc)
}

/// Build a JSON pointer (RFC 6901) string into jsonptr's `PointerBuf`.
fn json_ptr(pointer: &str) -> Result<json_patch::jsonptr::PointerBuf, Box<dyn std::error::Error>> {
    json_patch::jsonptr::PointerBuf::try_from(pointer)
        .map_err(|e| format!("invalid JSON pointer {pointer:?}: {e}").into())
}

/// Rewrite every `$ref` in `value` whose target is a definition in `per_defs` to a
/// type-prefixed definition in `out` (BFS over reachable definitions, so a
/// definition's own nested `$ref`s are also migrated). Per-type schemas are
/// self-contained, so this is all the composition needs: no cross-schema dedup.
fn rewrite_and_collect(
    value: &mut serde_json::Value,
    per_defs: &serde_json::Map<String, serde_json::Value>,
    type_name: &str,
    out: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut queue: Vec<String> = Vec::new();

    // Recursively rewrite `$ref`s in place, enqueuing the newly-referenced
    // prefixed definition name to be materialized below.
    fn rewrite_node(node: &mut serde_json::Value, type_name: &str, queue: &mut Vec<String>) {
        match node {
            serde_json::Value::Object(map) => {
                let rewrite =
                    map.get("$ref").and_then(|v| v.as_str()).and_then(|r| r.strip_prefix("#/definitions/")).map(
                        |target| {
                            let new_key = format!("{type_name}_{target}");
                            (new_key, target.to_string())
                        },
                    );
                if let Some((new_key, _target)) = rewrite {
                    map.insert("$ref".to_string(), serde_json::Value::String(format!("#/definitions/{new_key}")));
                    queue.push(new_key);
                }
                for (_k, v) in map.iter_mut() {
                    rewrite_node(v, type_name, queue);
                }
            }
            serde_json::Value::Array(arr) => {
                for v in arr.iter_mut() {
                    rewrite_node(v, type_name, queue);
                }
            }
            _ => {}
        }
    }

    rewrite_node(value, type_name, &mut queue);

    while let Some(new_key) = queue.pop() {
        if out.contains_key(&new_key) {
            continue;
        }
        let original = new_key.strip_prefix(&format!("{type_name}_"));
        let orig = original.ok_or_else(|| format!("internal: bad prefixed key {new_key}"))?.to_string();
        let def = per_defs
            .get(&orig)
            .cloned()
            .ok_or_else(|| format!("definition {orig} referenced but missing in {type_name} schema"))?;
        let mut def_value = def;
        rewrite_node(&mut def_value, type_name, &mut queue);
        out.insert(new_key, def_value);
    }
    Ok(())
}
