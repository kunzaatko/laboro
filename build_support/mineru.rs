// MinerU schema composition and Typify generation.
//
// Generates private MinerU parsing types and schema-aligned accessors from the
// version-controlled JSON Schemas into `OUT_DIR/`.
//
// For `content_list_v2`, the base schema and the per-type ("content part")
// schemas derived by `just gen-mineru-content-list` are composed into a single
// discriminated schema: `MineruElement` becomes a `oneOf` of per-type variants,
// each requiring `type` constrained to exactly one observed value and carrying
// the type-specific content shape. A composition-time compatibility overlay
// makes bbox nullable and optional before both Typify and access generation.

use std::fs;
use std::path::{Path, PathBuf};

use crate::build_support::BuildResult;
use crate::build_support::mineru_access;
use crate::build_support::output::write_generated_file;

/// Directory holding the MinerU JSON Schemas, relative to the repository root.
pub(crate) const MINERU_SCHEMA_DIR: &str = "schemas/mineru";

/// Compose the discriminated `content_list_v2` schema and generate Rust types
/// into `dest`.
///
/// Cargo input registration belongs to the build coordinator.
pub(crate) fn generate_types(schema_dir: &Path, dest: &Path) -> BuildResult<()> {
    // Compose the discriminated content_list_v2 schema (base + per-type) into an
    // in-memory document, then generate Rust types from it.
    let composed = compose_content_list_schema(schema_dir)?;
    let types = generate_typify_types(&composed)?;
    let access = mineru_access::generate_access(&composed, &types)?;
    write_generated_file(types, dest, "Typify output")?;
    write_generated_file(access, &dest.with_file_name("mineru_access.rs"), "MinerU typed access output")
}

fn generate_typify_types(composed: &serde_json::Value) -> BuildResult<syn::File> {
    use schemars_08::schema::RootSchema;
    use typify::{TypeSpace, TypeSpaceSettings};

    let root: RootSchema = serde_json::from_value(composed.clone())
        .map_err(|e| format!("composed content_list_v2 schema is not a consumable RootSchema: {e}"))?;
    let settings = TypeSpaceSettings::default();
    let mut types = TypeSpace::new(&settings);
    types
        .add_root_schema(root)
        .map_err(|e| format!("failed to generate types from composed content_list_v2 schema: {e}"))?;
    syn::parse2::<syn::File>(types.to_stream()).map_err(|e| format!("Typify generated invalid Rust: {e}").into())
}

/// Compose the `content_list_v2` schema: replace `MineruElement` with a `oneOf`
/// of per-type variants using an RFC 6902 JSON Patch.
///
/// Returns the composed in-memory schema; the version-controlled base and per-type
/// schema files are left unchanged.
pub(crate) fn compose_content_list_schema(schema_dir: &Path) -> BuildResult<serde_json::Value> {
    use serde_json::{Map, Value, json};

    let base_path = schema_dir.join("content_list_v2.schema.json");
    let base_text =
        fs::read_to_string(&base_path).map_err(|e| format!("failed to read {}: {e}", base_path.display()))?;
    let base: Value =
        serde_json::from_str(&base_text).map_err(|e| format!("failed to parse {}: {e}", base_path.display()))?;

    let content_dir = schema_dir.join("content");
    let mut type_files: Vec<PathBuf> = Vec::new();
    for entry in
        fs::read_dir(&content_dir).map_err(|e| format!("failed to enumerate {}: {e}", content_dir.display()))?
    {
        let path =
            entry.map_err(|e| format!("failed to enumerate an entry under {}: {e}", content_dir.display()))?.path();
        if path.extension().map(|x| x == "json").unwrap_or(false) {
            type_files.push(path);
        }
    }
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
        let source = fs::read_to_string(file).map_err(|e| format!("failed to read {}: {e}", file.display()))?;
        let per: Value =
            serde_json::from_str(&source).map_err(|e| format!("failed to parse {}: {e}", file.display()))?;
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
    apply_bbox_compatibility_overlay(&mut doc)?;
    Ok(doc)
}

/// Apply the reviewed optional-location widening to the composed schema only.
/// The inferred input files remain untouched; the exact same resulting value is
/// consumed by Typify and the schema-driven accessor generator.
fn apply_bbox_compatibility_overlay(doc: &mut serde_json::Value) -> BuildResult<()> {
    use serde_json::json;

    let root_ref = doc
        .get("items")
        .and_then(|pages| pages.get("items"))
        .and_then(|element| element.get("$ref"))
        .and_then(serde_json::Value::as_str)
        .ok_or("composed content_list_v2 schema has no page-item reference")?
        .to_owned();
    let root_name = root_ref
        .strip_prefix("#/definitions/")
        .ok_or_else(|| format!("unsupported page-item reference {root_ref:?}"))?;
    let variants = doc
        .get_mut("definitions")
        .and_then(serde_json::Value::as_object_mut)
        .and_then(|definitions| definitions.get_mut(root_name))
        .and_then(|element| element.get_mut("oneOf"))
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(|| format!("composed content_list_v2 root {root_ref:?} has no element oneOf"))?;

    for variant in variants {
        let label = variant.get("title").and_then(serde_json::Value::as_str).unwrap_or("<untitled>").to_owned();
        let properties = variant
            .get_mut("properties")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| format!("composed variant {label:?} has no properties object"))?;
        let bbox =
            properties.get_mut("bbox").ok_or_else(|| format!("composed variant {label:?} has no bbox property"))?;
        *bbox = json!({ "type": ["array", "null"], "items": { "type": "integer" } });

        let required = variant
            .get_mut("required")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or_else(|| format!("composed variant {label:?} has no required array"))?;
        required.retain(|name| name.as_str() != Some("bbox"));
    }
    Ok(())
}

/// Build a JSON pointer (RFC 6901) string into jsonptr's `PointerBuf`.
fn json_ptr(pointer: &str) -> BuildResult<json_patch::jsonptr::PointerBuf> {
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
) -> BuildResult<()> {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::{MINERU_SCHEMA_DIR, compose_content_list_schema, generate_typify_types};
    use crate::build_support::BuildResult;
    use crate::build_support::mineru_access;

    fn schema_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(MINERU_SCHEMA_DIR)
    }

    fn root_definition(schema: &Value) -> &Value {
        let reference = schema
            .get("items")
            .and_then(|pages| pages.get("items"))
            .and_then(|item| item.get("$ref"))
            .and_then(Value::as_str)
            .expect("root page-item ref");
        let name = reference.strip_prefix("#/definitions/").expect("definition reference");
        schema
            .get("definitions")
            .and_then(Value::as_object)
            .and_then(|definitions| definitions.get(name))
            .expect("root definition")
    }

    fn root_definition_mut(schema: &mut Value) -> &mut Value {
        let reference = schema
            .get("items")
            .and_then(|pages| pages.get("items"))
            .and_then(|item| item.get("$ref"))
            .and_then(Value::as_str)
            .expect("root page-item ref")
            .to_owned();
        let name = reference.strip_prefix("#/definitions/").expect("definition reference").to_owned();
        schema
            .get_mut("definitions")
            .and_then(Value::as_object_mut)
            .and_then(|definitions| definitions.get_mut(&name))
            .expect("root definition")
    }

    fn definition<'a>(schema: &'a Value, name: &str) -> &'a Value {
        schema
            .get("definitions")
            .and_then(Value::as_object)
            .and_then(|definitions| definitions.get(name))
            .expect("schema definition")
    }

    fn definition_mut<'a>(schema: &'a mut Value, name: &str) -> &'a mut Value {
        schema
            .get_mut("definitions")
            .and_then(Value::as_object_mut)
            .and_then(|definitions| definitions.get_mut(name))
            .expect("schema definition")
    }

    fn struct_field<'a>(file: &'a syn::File, name: &str) -> Option<&'a syn::Field> {
        file.items.iter().find_map(|item| {
            let syn::Item::Struct(item_struct) = item else {
                return None;
            };
            let syn::Fields::Named(fields) = &item_struct.fields else {
                return None;
            };
            fields.named.iter().find(|field| field.ident.as_ref().is_some_and(|ident| ident == name))
        })
    }

    fn struct_field_mut<'a>(file: &'a mut syn::File, name: &str) -> Option<&'a mut syn::Field> {
        file.items.iter_mut().find_map(|item| {
            let syn::Item::Struct(item_struct) = item else {
                return None;
            };
            let syn::Fields::Named(fields) = &mut item_struct.fields else {
                return None;
            };
            fields.named.iter_mut().find(|field| field.ident.as_ref().is_some_and(|ident| ident == name))
        })
    }

    fn first_element_bbox_field_mut(file: &mut syn::File) -> Option<&mut syn::Field> {
        file.items.iter_mut().find_map(|item| {
            let syn::Item::Enum(item_enum) = item else {
                return None;
            };
            item_enum.variants.iter_mut().find_map(|variant| {
                let syn::Fields::Named(fields) = &mut variant.fields else {
                    return None;
                };
                fields.named.iter_mut().find(|field| field.ident.as_ref().is_some_and(|ident| ident == "bbox"))
            })
        })
    }

    fn has_bare_serde_default(field: &syn::Field) -> bool {
        field.attrs.iter().filter(|attr| attr.path().is_ident("serde")).any(|attr| match &attr.meta {
            syn::Meta::List(meta) => meta.tokens.to_string().split(',').any(|entry| entry.trim() == "default"),
            _ => false,
        })
    }

    fn type_last_ident(ty: &syn::Type) -> Option<String> {
        let syn::Type::Path(path) = ty else {
            return None;
        };
        path.path.segments.last().map(|segment| segment.ident.to_string())
    }

    fn access_error(result: BuildResult<syn::File>, context: &str) -> Box<dyn std::error::Error> {
        match result {
            Err(error) => error,
            Ok(_) => panic!("{context}"),
        }
    }

    #[test]
    fn composed_bbox_contract_is_exact_and_optional_for_every_variant() {
        let composed = compose_content_list_schema(&schema_dir()).expect("compose the actual inferred inputs");
        let variants = root_definition(&composed)["oneOf"].as_array().expect("outer oneOf");
        assert!(!variants.is_empty());
        for variant in variants {
            let tag = variant["properties"]["type"]["enum"][0].as_str().expect("outer tag");
            assert_eq!(
                variant["properties"]["bbox"],
                json!({ "type": ["array", "null"], "items": { "type": "integer" } }),
                "bbox schema for {tag}"
            );
            assert!(
                !variant["required"].as_array().expect("required list").iter().any(|name| name == "bbox"),
                "bbox must be optional for {tag}"
            );
        }
    }

    #[test]
    fn a_new_typed_nested_run_field_is_visited_without_manual_dispatch() {
        let mut composed = compose_content_list_schema(&schema_dir()).expect("compose inputs");
        let paragraph_variant = root_definition_mut(&mut composed)["oneOf"]
            .as_array_mut()
            .expect("outer oneOf")
            .iter_mut()
            .find(|variant| variant["properties"]["type"]["enum"][0] == "paragraph")
            .expect("paragraph variant");
        let content_ref = paragraph_variant["properties"]["content"]["$ref"].as_str().expect("content ref").to_owned();
        let content_name = content_ref.strip_prefix("#/definitions/").expect("content definition").to_owned();
        let run_ref = definition(&composed, &content_name)["properties"]["paragraph_content"]["items"]["$ref"]
            .as_str()
            .expect("existing typed run ref")
            .to_owned();
        definition_mut(&mut composed, &content_name)["properties"]["future_runs"] = json!({
            "type": "array",
            "items": { "$ref": run_ref }
        });

        let rust_types = generate_typify_types(&composed).expect("Typify supports the added optional run array");
        let future_runs = struct_field(&rust_types, "future_runs").expect("Typify field");
        assert_eq!(type_last_ident(&future_runs.ty).as_deref(), Some("Vec"));
        assert!(has_bare_serde_default(future_runs), "Typify must default omitted optional arrays to empty");
        let access =
            mineru_access::generate_access(&composed, &rust_types).expect("access follows added schema member");
        let generated = prettyplease::unparse(&access);
        assert!(generated.contains("future_runs"), "new nested property must be visited by generated access");
        assert!(generated.contains("&value.future_runs"), "visitor must read the generated field");
        assert!(
            generated.contains("for __array_item in &value.future_runs"),
            "visitor must iterate the defaulted collection"
        );

        let mut empty_schema_default = composed.clone();
        definition_mut(&mut empty_schema_default, &content_name)["properties"]["future_runs"]["default"] = json!([]);
        mineru_access::generate_access(&empty_schema_default, &rust_types)
            .expect("an explicitly empty optional collection default contributes no source facts");

        let mut missing_default = rust_types.clone();
        struct_field_mut(&mut missing_default, "future_runs")
            .expect("Typify field")
            .attrs
            .retain(|attr| !attr.path().is_ident("serde"));
        let error = access_error(
            mineru_access::generate_access(&composed, &missing_default),
            "optional Vec without Serde default has unsupported omission semantics",
        );
        let message = error.to_string();
        assert!(message.contains("future_runs"), "missing contextual field path: {message}");
        assert!(message.contains("serde(default)"), "missing default explanation: {message}");
    }

    #[test]
    fn nullable_bbox_requires_option_and_rejects_a_vec_wrapper() {
        let composed = compose_content_list_schema(&schema_dir()).expect("compose inputs");
        let mut rust_types = generate_typify_types(&composed).expect("actual Typify output");
        let bbox = first_element_bbox_field_mut(&mut rust_types).expect("outer generated bbox field");
        assert_eq!(type_last_ident(&bbox.ty).as_deref(), Some("Option"));
        bbox.ty = syn::parse_str("::std::vec::Vec<i64>").expect("syntactically valid wrong wrapper");

        let error =
            access_error(mineru_access::generate_access(&composed, &rust_types), "nullable bbox must remain Option");
        let message = error.to_string();
        assert!(message.contains("bbox"), "missing bbox schema path: {message}");
        assert!(
            message.contains("nullable schema member must map to Typify Option<T>"),
            "missing wrapper mismatch: {message}"
        );
    }

    #[test]
    fn nonempty_optional_collection_defaults_are_rejected_as_fabricated_facts() {
        let mut composed = compose_content_list_schema(&schema_dir()).expect("compose inputs");
        let paragraph_variant = root_definition_mut(&mut composed)["oneOf"]
            .as_array_mut()
            .expect("outer oneOf")
            .iter_mut()
            .find(|variant| variant["properties"]["type"]["enum"][0] == "paragraph")
            .expect("paragraph variant");
        let content_ref = paragraph_variant["properties"]["content"]["$ref"].as_str().expect("content ref").to_owned();
        let content_name = content_ref.strip_prefix("#/definitions/").expect("content definition").to_owned();
        let run_ref = definition(&composed, &content_name)["properties"]["paragraph_content"]["items"]["$ref"]
            .as_str()
            .expect("existing typed run ref")
            .to_owned();
        definition_mut(&mut composed, &content_name)["properties"]["future_runs"] = json!({
            "type": "array",
            "items": { "$ref": run_ref }
        });
        let rust_types = generate_typify_types(&composed).expect("Typify supports the optional run array");
        definition_mut(&mut composed, &content_name)["properties"]["future_runs"]["default"] =
            json!([{ "type": "text", "content": "fabricated" }]);

        let error = access_error(
            mineru_access::generate_access(&composed, &rust_types),
            "nonempty schema defaults cannot invent nested source facts",
        );
        let message = error.to_string();
        assert!(message.contains("future_runs"), "missing contextual field path: {message}");
        assert!(
            message.contains("nonempty defaults could fabricate source facts"),
            "missing default explanation: {message}"
        );
    }

    #[test]
    fn unresolved_nested_reference_fails_with_its_schema_path() {
        let mut composed = compose_content_list_schema(&schema_dir()).expect("compose inputs");
        let rust_types = generate_typify_types(&composed).expect("generate supported baseline types");
        let paragraph_variant = root_definition_mut(&mut composed)["oneOf"]
            .as_array_mut()
            .expect("outer oneOf")
            .iter_mut()
            .find(|variant| variant["properties"]["type"]["enum"][0] == "paragraph")
            .expect("paragraph variant");
        let content_ref = paragraph_variant["properties"]["content"]["$ref"].as_str().expect("content ref").to_owned();
        let content_name = content_ref.strip_prefix("#/definitions/").expect("content definition").to_owned();
        definition_mut(&mut composed, &content_name)["properties"]["paragraph_content"]["items"]["$ref"] =
            json!("#/definitions/missing_nested_run");

        let error = match mineru_access::generate_access(&composed, &rust_types) {
            Err(error) => error,
            Ok(_) => panic!("unresolved refs must fail"),
        };
        let message = error.to_string();
        assert!(message.contains("paragraph_content/items"), "missing contextual schema path: {message}");
        assert!(message.contains("missing_nested_run"), "missing reference name: {message}");
    }
}
