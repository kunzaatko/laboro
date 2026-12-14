//! Tests for the MinerU `content_list_v2` schema-generation and build-time
//! composition drift (tasks 1.3a-1.3c, 4.2a, 4.2b).
//!
//! These pin the inferred input artifacts and exercise the actual Typify output
//! included by the application, including the composition-time optional bbox
//! widening. The raw inferred schema files remain unchanged.

use std::path::PathBuf;

use serde_json::Value;

use super::Element;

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

#[test]
fn generated_typify_element_accepts_absent_null_and_integer_bbox() {
    let content = serde_json::json!({
        "type": "paragraph",
        "content": { "paragraph_content": [{ "type": "text", "content": "same" }] }
    });
    let mut without = content.clone();
    let absent: Element = serde_json::from_value(without.clone()).expect("missing bbox is accepted");
    assert_eq!(absent.bbox_coords(), None);

    without["bbox"] = Value::Null;
    let null: Element = serde_json::from_value(without).expect("null bbox is accepted");
    assert_eq!(null.bbox_coords(), None);

    let mut located = content;
    located["bbox"] = serde_json::json!([0, 0, 0, 0]);
    let zero: Element = serde_json::from_value(located).expect("integer bbox is accepted");
    assert_eq!(zero.bbox_coords(), Some([0, 0, 0, 0].as_slice()));
}

#[test]
fn generated_dispatch_covers_every_current_element_variant_without_location() {
    let variants = [
        ("algorithm", serde_json::json!({"algorithm_caption": [], "algorithm_content": []})),
        (
            "chart",
            serde_json::json!({
                "image_source": {"path": "chart.png"}, "content": "", "chart_caption": [], "chart_footnote": []
            }),
        ),
        ("code", serde_json::json!({"code_caption": [], "code_content": [], "code_language": "txt"})),
        (
            "equation_interline",
            serde_json::json!({"image_source": {"path": "equation.png"}, "math_content": "x", "math_type": "latex"}),
        ),
        (
            "image",
            serde_json::json!({
                "image_source": {"path": "image.png"}, "content": "", "image_caption": [], "image_footnote": []
            }),
        ),
        ("list", serde_json::json!({"list_type": "reference_list", "list_items": []})),
        ("page_aside_text", serde_json::json!({"page_aside_text_content": []})),
        ("page_footer", serde_json::json!({"page_footer_content": []})),
        ("page_footnote", serde_json::json!({"page_footnote_content": []})),
        ("page_header", serde_json::json!({"page_header_content": []})),
        ("page_number", serde_json::json!({"page_number_content": []})),
        ("paragraph", serde_json::json!({"paragraph_content": []})),
        (
            "table",
            serde_json::json!({
                "image_source": {"path": "table.png"}, "table_caption": [], "table_footnote": [],
                "html": "<table></table>", "table_type": "simple_table", "table_nest_level": 0
            }),
        ),
        ("title", serde_json::json!({"title_content": [], "level": 1})),
    ];

    for (kind, content) in variants {
        let element: Element = serde_json::from_value(serde_json::json!({"type": kind, "content": content}))
            .unwrap_or_else(|error| panic!("{kind} should deserialize with absent bbox: {error}"));
        assert_eq!(element.kind(), kind);
        assert_eq!(element.bbox_coords(), None);
        assert!(element.nested_types().is_empty(), "empty nested content for {kind}");
    }
}

/// Pins `kind`, `bbox_coords` and `nested_types` for one populated element per variant.
#[test]
fn accessors_report_kind_bbox_and_nested_types_for_every_variant() {
    let eq = serde_json::json!({"type": "equation_inline", "content": "x"});
    let text = serde_json::json!({"type": "text", "content": "t"});
    let both = serde_json::json!([eq, text]);
    let only_text = serde_json::json!([text]);
    let variants = [
        (
            "algorithm",
            serde_json::json!({"algorithm_caption": [eq], "algorithm_content": both}),
            vec!["equation_inline", "text"],
        ),
        (
            "chart",
            serde_json::json!({
                "image_source": {"path": "c.png"}, "content": "", "chart_caption": both, "chart_footnote": [text]
            }),
            vec!["equation_inline", "text"],
        ),
        (
            "code",
            serde_json::json!({"code_caption": only_text, "code_content": only_text, "code_language": "txt"}),
            vec!["text"],
        ),
        (
            "equation_interline",
            serde_json::json!({"image_source": {"path": "e.png"}, "math_content": "x", "math_type": "latex"}),
            vec![],
        ),
        (
            "image",
            serde_json::json!({
                "image_source": {"path": "i.png"}, "content": "", "image_caption": both, "image_footnote": only_text
            }),
            vec!["equation_inline", "text"],
        ),
        (
            "list",
            serde_json::json!({
                "list_type": "reference_list", "list_items": [{"item_type": "text", "item_content": only_text}]
            }),
            vec!["text"],
        ),
        ("page_aside_text", serde_json::json!({"page_aside_text_content": only_text}), vec!["text"]),
        ("page_footer", serde_json::json!({"page_footer_content": only_text}), vec!["text"]),
        ("page_footnote", serde_json::json!({"page_footnote_content": both}), vec!["equation_inline", "text"]),
        ("page_header", serde_json::json!({"page_header_content": only_text}), vec!["text"]),
        ("page_number", serde_json::json!({"page_number_content": only_text}), vec!["text"]),
        ("paragraph", serde_json::json!({"paragraph_content": both}), vec!["equation_inline", "text"]),
        (
            "table",
            serde_json::json!({
                "image_source": {"path": "t.png"}, "table_caption": both, "table_footnote": [text],
                "html": "<table></table>", "table_type": "simple_table", "table_nest_level": 0
            }),
            vec!["equation_inline", "text"],
        ),
        ("title", serde_json::json!({"title_content": both, "level": 1}), vec!["equation_inline", "text"]),
    ];

    for (kind, content, expected) in variants {
        let element: Element =
            serde_json::from_value(serde_json::json!({"type": kind, "bbox": [1, 2, 3, 4], "content": content}))
                .unwrap_or_else(|error| panic!("{kind} should deserialize: {error}"));
        assert_eq!(element.kind(), kind);
        assert_eq!(element.bbox_coords(), Some([1, 2, 3, 4].as_slice()));
        assert_eq!(element.nested_types(), expected, "nested types for {kind}");
    }
}
