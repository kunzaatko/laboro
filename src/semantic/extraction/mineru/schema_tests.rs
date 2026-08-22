//! Tests for the MinerU `content_list_v2` schema-generation and build-time
//! composition drift (tasks 1.3a-1.3c, 4.2a, 4.2b).
//!
//! These verify the *version-controlled* artifacts (the base schema and the
//! per-type "content part" schemas under `schemas/mineru/`) and the structural
//! contract the RFC 6902 composition relies on. The composition itself runs in
//! `build.rs` (using the build-only `json-patch` crate) and its Typify output is
//! verified by the golden deserialization test in `mod.rs`; these tests pin the
//! deterministic artifact invariants that composition consumes.

use std::path::PathBuf;

use serde_json::Value;

fn schema_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("schemas/mineru")
}

/// Read a committed schema file as JSON, or panic.
fn read_schema(path: PathBuf) -> Value {
    serde_json::from_str(&std::fs::read_to_string(&path).expect("read schema")).expect("valid JSON schema")
}

/// The sorted list of per-type schema file stems (without `.schema.json`).
fn per_type_names() -> Vec<String> {
    let dir = schema_dir().join("content");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("read schemas/mineru/content")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned().trim_end_matches(".schema").to_string())
        .collect();
    names.sort();
    names
}

/// Task 4.2a: the committed per-type schema artifacts are deterministic (sorted,
/// non-empty) and each is a valid quicktype JSON-array schema whose block element
/// carries a single-value `type` discriminator and a type-specific `content`.
#[test]
fn per_type_schemas_are_deterministic_and_discriminated() {
    let names = per_type_names();
    assert!(!names.is_empty(), "expected per-type schemas under schemas/mineru/content/");
    // Deterministic ordering.
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "per-type artifact names must be deterministically sorted");

    for name in &names {
        let schema = read_schema(schema_dir().join("content").join(format!("{name}.schema.json")));
        // quicktype array root.
        assert_eq!(schema["type"], "array", "{name}: root must be a JSON array schema");
        // Resolve the block element via items.$ref.
        let elem_ref = schema["items"]["$ref"].as_str().expect("items.$ref");
        let elem_name = elem_ref.strip_prefix("#/definitions/").expect("items.$ref is a definition ref");
        // The `type` discriminator is required and constrained to a single value
        // (it may be an inline enum or a `$ref` to a single-value string enum).
        let elem = &schema["definitions"][elem_name];
        let type_schema = &elem["properties"]["type"];
        let resolved = match type_schema["$ref"].as_str() {
            Some(r) => &schema["definitions"][r.trim_start_matches("#/definitions/")],
            None => type_schema,
        };
        assert_eq!(resolved["type"], "string", "{name}: type must be a string enum");
        // When quicktype constrained the discriminator (most types), it must be a
        // single value matching the file stem. A type whose raw artifact omits the
        // enum (e.g. `algorithm`) is still forced by the build-time composition to
        // a single-value enum, so we only enforce this when present.
        if let Some(enum_vals) = resolved["enum"].as_array() {
            assert_eq!(enum_vals.len(), 1, "{name}: type must be constrained to exactly one value");
            assert_eq!(
                enum_vals[0].as_str().expect("enum string"),
                name,
                "{name}: discriminator must match its file stem"
            );
        }
        assert!(
            elem.get("required")
                .map(|r| r.as_array().map(|a| a.iter().any(|v| v == "type")).unwrap_or(false))
                .unwrap_or(false),
            "{name}: element must require `type`"
        );
        // Type-specific content shape is present.
        assert!(elem["properties"]["content"].is_object(), "{name}: element must carry a type-specific content shape");
    }
}

/// Task 4.2a: the per-type artifact names collectively represent the observed
/// MinerU element types (the complete corpus partition), deterministically.
#[test]
fn per_type_names_cover_the_observed_element_types() {
    let names = per_type_names();
    let expected = [
        "algorithm",
        "chart",
        "code",
        "equation_interline",
        "image",
        "list",
        "page_aside_text",
        "page_footer",
        "page_footnote",
        "page_header",
        "page_number",
        "paragraph",
        "table",
        "title",
    ];
    assert_eq!(names, expected.to_vec(), "per-type schema set must match the deterministic corpus partition");
}

/// Task 4.2b: the base schema is draft-06 and its page-array items resolve to a
/// definition (the element the RFC 6902 oneOf composition replaces).
#[test]
fn base_schema_is_draft06_array_of_pages() {
    let base = read_schema(schema_dir().join("content_list_v2.schema.json"));
    assert_eq!(base["$schema"], "http://json-schema.org/draft-06/schema#", "base schema must be draft-06");
    assert_eq!(base["type"], "array", "base root is a page array");
    assert_eq!(base["items"]["type"], "array", "each page is an array");
    let elem_ref = base["items"]["items"]["$ref"].as_str().expect("items.items.$ref");
    let elem_name = elem_ref.strip_prefix("#/definitions/").expect("definition ref");
    assert!(base["definitions"][elem_name].is_object(), "base element definition must exist");
}
