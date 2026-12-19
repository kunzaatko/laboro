//! Tests invoke the real offline build functions, never parallel test generators.

use std::path::PathBuf;

use serde_json::json;

use crate::build_support::{BuildContext, coordinator};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn schema_codegen_sdk_construction_defaults_match_wire_omission() {
    use crate::zotero::generated::zotero_web::types;

    let data = types::ReadItemData {
        item_type: "book".into(),
        ..Default::default()
    };
    assert!(data.title.is_none());
    assert!(data.key.is_none());
    assert!(data.version.is_none());
    assert!(data.collections.is_empty());
    assert!(data.creators.is_empty());
    assert!(data.tags.is_empty());
    let decoded: types::ReadItemData = serde_json::from_value(json!({"itemType":"book"})).expect("required field");
    assert_eq!(serde_json::to_value(&data).expect("data"), serde_json::to_value(decoded).expect("decoded data"));

    let write_data = types::ItemData {
        item_type: "book".into(),
        ..Default::default()
    };
    let decoded_write: types::ItemData = serde_json::from_value(json!({"itemType":"book"})).expect("write itemType");
    assert_eq!(
        serde_json::to_value(write_data).expect("write data"),
        serde_json::to_value(decoded_write).expect("decoded write data")
    );

    let read: types::ReadItemData = serde_json::from_value(json!({
        "itemType":"attachment",
        "DOI":"10.1234/example",
        "charset":"utf-8",
        "citationKey":"smith2023optics",
        "deleted":true,
        "relations":{"dc:relation":["one","two"]}
    }))
    .expect("read-only source fields and trash flag");
    assert_eq!(read.citation_key.as_deref(), Some("smith2023optics"));
    assert!(!read.extra.contains_key("citationKey"));
    let read_json = serde_json::to_value(read).expect("serialize read DTO");
    assert_eq!(read_json["DOI"], "10.1234/example");
    assert_eq!(read_json["charset"], "utf-8");
    assert_eq!(read_json["deleted"], true);
    assert_eq!(read_json["relations"]["dc:relation"], json!(["one", "two"]));
    for flag in [json!(false), json!(true), json!(0), json!(1)] {
        let value: types::ReadItemData =
            serde_json::from_value(json!({"itemType":"book","deleted":flag})).expect("binary read flag");
        assert_eq!(serde_json::to_value(value).expect("serialize read flag")["deleted"], flag);
    }

    // Fields the write SDK type does not declare (the type-specific ones) are kept in its flattened
    // `extra` map and sent unchanged; the Zotero API validates them per item type.
    let raw_create = json!([{"itemType":"book","ISBN":"9780262033848","extra":"note","numPages":"1312"}]);
    let write_items: Vec<types::ItemData> = serde_json::from_value(raw_create.clone()).expect("write SDK item data");
    assert_eq!(serde_json::to_value(write_items).expect("serialize create payload"), raw_create);
    let patch = json!({"DOI":"10.1234/example","date":"2020"});
    let typed_patch: types::ItemPatch = serde_json::from_value(patch.clone()).expect("patch");
    assert_eq!(serde_json::to_value(typed_patch).expect("serialize patch"), patch);

    let item = types::Item {
        data,
        key: "ABCD2345".into(),
        version: 3,
        ..Default::default()
    };
    let decoded: types::Item = serde_json::from_value(json!({"data":{"itemType":"book"},"key":"ABCD2345","version":3}))
        .expect("required fields");
    assert_eq!(serde_json::to_value(item).expect("item"), serde_json::to_value(decoded).expect("decoded item"));
    assert!(types::Item::default().data.item_type.is_empty());

    let data = types::CollectionData {
        name: "Research".into(),
        ..Default::default()
    };
    let decoded: types::CollectionData = serde_json::from_value(json!({"name":"Research"})).expect("required name");
    assert_eq!(
        serde_json::to_value(&data).expect("collection data"),
        serde_json::to_value(decoded).expect("decoded data")
    );
    let collection = types::Collection {
        data,
        key: "ABCD2345".into(),
        version: 3,
        ..Default::default()
    };
    let decoded: types::Collection =
        serde_json::from_value(json!({"data":{"name":"Research"},"key":"ABCD2345","version":3}))
            .expect("required fields");
    assert_eq!(
        serde_json::to_value(collection).expect("collection"),
        serde_json::to_value(decoded).expect("decoded collection")
    );
}

#[test]
fn schema_codegen_sdk_defaults_preserve_required_wire_fields() {
    use crate::zotero::generated::zotero_web::types;

    assert!(serde_json::from_value::<types::ItemData>(json!({})).is_err());
    assert!(serde_json::from_value::<types::ReadItemData>(json!({})).is_err());
    assert!(serde_json::from_value::<types::CollectionData>(json!({})).is_err());
    let item = json!({"data":{"itemType":"book"},"key":"ABCD2345","version":3});
    let collection = json!({"data":{"name":"Research"},"key":"ABCD2345","version":3});
    for field in ["data", "key", "version"] {
        let mut incomplete = item.clone();
        incomplete.as_object_mut().expect("object").remove(field);
        assert!(serde_json::from_value::<types::Item>(incomplete).is_err(), "required Item.{field}");
        let mut incomplete = collection.clone();
        incomplete.as_object_mut().expect("object").remove(field);
        assert!(serde_json::from_value::<types::Collection>(incomplete).is_err(), "required Collection.{field}");
    }
    for (schema, required) in [
        (serde_json::to_value(schemars::schema_for!(types::ItemData)).expect("schema"), "itemType"),
        (serde_json::to_value(schemars::schema_for!(types::ReadItemData)).expect("schema"), "itemType"),
        (serde_json::to_value(schemars::schema_for!(types::CollectionData)).expect("schema"), "name"),
    ] {
        assert!(
            schema["required"].as_array().expect("required list").contains(&json!(required)),
            "{required} remains required in generated schema"
        );
    }
    let read_schema = serde_json::to_value(schemars::schema_for!(types::ReadItemData)).expect("read schema");
    assert!(!read_schema["required"].as_array().expect("required list").contains(&json!("deleted")));
}

#[test]
fn schema_codegen_inputs_track_add_remove_and_content_changes() {
    let directory = tempfile::tempdir().expect("directory");
    for path in ["build_support", "openapi"] {
        std::fs::create_dir_all(directory.path().join(path)).expect("create input directories");
    }
    for path in ["build.rs", "openapi/zotero-web-api.json", "openapi/mineru-api.json"] {
        std::fs::write(directory.path().join(path), b"baseline").expect("write input");
    }
    let initial = coordinator::input_paths(directory.path()).expect("inputs");
    let added = directory.path().join("build_support/added.schema.json");
    std::fs::write(&added, b"{}").expect("new schema");
    let changed = coordinator::input_paths(directory.path()).expect("new inputs");
    assert!(changed.contains(&added));
    assert!(changed.contains(&directory.path().join("build_support")));
    assert_eq!(changed.len(), initial.len() + 1);
    std::fs::write(&added, b"{\"type\":\"string\"}").expect("change schema");
    assert!(coordinator::input_paths(directory.path()).expect("inputs").contains(&added));
    std::fs::remove_file(added).expect("remove schema");
    assert_eq!(coordinator::input_paths(directory.path()).expect("inputs"), initial);

    std::fs::remove_dir(directory.path().join("build_support")).expect("remove required input");
    let error = coordinator::input_paths(directory.path()).expect_err("missing required input");
    assert!(error.to_string().contains(&directory.path().join("build_support").display().to_string()));
}

#[test]
fn schema_codegen_all_outputs_are_byte_identical() {
    let first = tempfile::tempdir().expect("first");
    let second = tempfile::tempdir().expect("second");
    for directory in [first.path(), second.path()] {
        coordinator::run(&BuildContext {
            manifest_dir: root(),
            out_dir: directory.into(),
        })
        .expect("actual generators");
    }
    let mut files: Vec<_> =
        std::fs::read_dir(first.path()).expect("outputs").map(|entry| entry.expect("entry").file_name()).collect();
    files.sort();
    let mut second_files: Vec<_> =
        std::fs::read_dir(second.path()).expect("outputs").map(|entry| entry.expect("entry").file_name()).collect();
    second_files.sort();
    assert_eq!(files, second_files, "generated output inventory must be deterministic");
    assert!(files.iter().any(|name| name == "codegen.rs"));
    for file in files {
        assert_eq!(
            std::fs::read(first.path().join(&file)).expect("first"),
            std::fs::read(second.path().join(&file)).expect("second"),
            "{}",
            file.to_string_lossy()
        );
    }
}
