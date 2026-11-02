//! Tests invoke the real offline build functions, never parallel test generators.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::build_support::{BuildContext, coordinator, zotero_schema};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn schema_codegen_sdk_construction_defaults_match_wire_omission() {
    use crate::zotero::generated::zotero_web::types;

    let data = types::ItemData {
        item_type: "book".into(),
        ..Default::default()
    };
    assert!(data.title.is_none());
    assert!(data.key.is_none());
    assert!(data.version.is_none());
    assert!(data.collections.is_empty());
    assert!(data.creators.is_empty());
    assert!(data.tags.is_empty());
    let decoded: types::ItemData = serde_json::from_value(json!({"itemType":"book"})).expect("required field");
    assert_eq!(serde_json::to_value(&data).expect("data"), serde_json::to_value(decoded).expect("decoded data"));

    let item = types::Item {
        data,
        key: "ABCD2345".into(),
        version: 3,
        ..Default::default()
    };
    let decoded: types::Item = serde_json::from_value(json!({"data":{"itemType":"book"},"key":"ABCD2345","version":3}))
        .expect("required fields");
    assert_eq!(serde_json::to_value(item).expect("item"), serde_json::to_value(decoded).expect("decoded item"));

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
        (serde_json::to_value(schemars::schema_for!(types::CollectionData)).expect("schema"), "name"),
    ] {
        assert!(
            schema["required"].as_array().expect("required list").contains(&json!(required)),
            "{required} remains required in generated schema"
        );
    }
}

fn inputs() -> (Value, Value) {
    let path = root().join("schemas/zotero");
    (
        serde_json::from_slice(&std::fs::read(path.join("api-schema.json")).expect("catalog")).expect("catalog JSON"),
        serde_json::from_slice(&std::fs::read(path.join("payload-overlay.json")).expect("overlay"))
            .expect("overlay JSON"),
    )
}

#[test]
fn schema_codegen_exact_curated_allowlists() {
    let registry = zotero_schema::load(&root().join("schemas/zotero")).expect("registry");
    let parent: Vec<_> = registry.roots["parent_item"].iter().map(|field| field.wire.as_str()).collect();
    assert_eq!(
        parent,
        [
            "key",
            "itemType",
            "title",
            "abstractNote",
            "shortTitle",
            "publicationTitle",
            "bookTitle",
            "conferenceName",
            "proceedingsTitle",
            "university",
            "publisher",
            "place",
            "date",
            "language",
            "volume",
            "issue",
            "pages",
            "edition",
            "series",
            "seriesTitle",
            "DOI",
            "ISBN",
            "ISSN",
            "url",
            "rights",
            "archive",
            "archiveLocation",
            "callNumber",
            "libraryCatalog",
            "extra",
            "version",
            "dateAdded",
            "dateModified",
            "creators",
            "tags",
            "collections",
            "relations",
            "links"
        ]
    );
    let attachment: Vec<_> = registry.roots["attachment"].iter().map(|field| field.wire.as_str()).collect();
    assert_eq!(
        attachment,
        [
            "key",
            "itemType",
            "parentItem",
            "linkMode",
            "title",
            "contentType",
            "filename",
            "charset",
            "version",
            "dateAdded",
            "dateModified",
            "tags",
            "relations",
            "links"
        ]
    );
}

#[test]
fn schema_codegen_catalog_drift_is_explicit_and_never_renames_aliases() {
    let catalog = json!({"version":1,"itemTypes":[{"itemType":"book","fields":[{"field":"title"},{"field":"bookTitle","baseField":"title"}],"creatorTypes":[]}]});
    let normalized = zotero_schema::catalog_fields(&catalog).expect("fields");
    assert_eq!(normalized.fields.into_iter().collect::<Vec<_>>(), ["bookTitle", "title"]);
    assert_eq!(normalized.base_fields.get(&("book".into(), "bookTitle".into())), Some(&"title".into()));
    let mut invalid = catalog.clone();
    invalid["itemTypes"][0]["fields"][1]["baseField"] = json!("abstractBaseConcept");
    assert!(zotero_schema::catalog_fields(&invalid).is_ok(), "base concepts need not be actual item fields");
    invalid["itemTypes"][0]["fields"][1]["baseField"] = json!(42);
    assert!(zotero_schema::catalog_fields(&invalid).is_err());
    let mut duplicate = catalog;
    duplicate["itemTypes"][0]["fields"][1]["field"] = json!("title");
    assert!(zotero_schema::catalog_fields(&duplicate).is_err());
    let (catalog, mut overlay) = inputs();
    overlay["roots"]["parent_item"][0]["source"] = json!("arbitrary_code");
    assert!(zotero_schema::normalize(&catalog, &overlay).is_err());
    overlay["roots"]["parent_item"][0]["source"] = json!("catalog");
    overlay["roots"]["parent_item"][0]["wire"] = json!("notAnOfficialField");
    assert!(zotero_schema::normalize(&catalog, &overlay).is_err());
}

#[test]
fn schema_codegen_source_augmentation_preserves_write_contracts() {
    let registry = zotero_schema::load(&root().join("schemas/zotero")).expect("registry");
    let mut document: Value =
        serde_json::from_slice(&std::fs::read(root().join("openapi/zotero-web-api.json")).expect("spec"))
            .expect("JSON");
    let writes = (
        document["components"]["schemas"]["Relations"].clone(),
        document["components"]["schemas"]["ItemPatch"].clone(),
    );
    zotero_schema::augment_openapi(&mut document, &registry).expect("augment");
    assert_eq!(document["components"]["schemas"]["ItemData"]["properties"]["DOI"]["type"], "string");
    assert_eq!(document["components"]["schemas"]["ItemData"]["properties"]["charset"]["type"], "string");
    assert_eq!(
        writes,
        (
            document["components"]["schemas"]["Relations"].clone(),
            document["components"]["schemas"]["ItemPatch"].clone()
        )
    );
    let mut conflicting = document;
    conflicting["components"]["schemas"]["ItemData"]["properties"]["DOI"]["type"] = json!("integer");
    let error = zotero_schema::augment_openapi(&mut conflicting, &registry).expect_err("conflict");
    assert!(error.to_string().contains("DOI"));
}

#[test]
fn schema_codegen_snapshot_digest_mismatch_fails_closed() {
    let directory = tempfile::tempdir().expect("temporary directory");
    for name in ["api-schema.json", "api-schema.provenance.json", "payload-overlay.json"] {
        std::fs::copy(root().join("schemas/zotero").join(name), directory.path().join(name)).expect("copy");
    }
    std::fs::write(directory.path().join("api-schema.json"), b"{}").expect("corrupt");
    assert!(zotero_schema::load(directory.path()).is_err());
}

#[test]
fn schema_codegen_inputs_track_add_remove_and_content_changes() {
    let directory = tempfile::tempdir().expect("directory");
    for path in ["build_support", "openapi", "schemas/mineru/content", "schemas/zotero"] {
        std::fs::create_dir_all(directory.path().join(path)).expect("create input directories");
    }
    for path in ["build.rs", "openapi/zotero-web-api.json"] {
        std::fs::write(directory.path().join(path), b"baseline").expect("write input");
    }
    let initial = coordinator::input_paths(directory.path()).expect("inputs");
    let added = directory.path().join("schemas/mineru/content/added.schema.json");
    std::fs::write(&added, b"{}").expect("new schema");
    let changed = coordinator::input_paths(directory.path()).expect("new inputs");
    assert!(changed.contains(&added));
    assert!(changed.contains(&directory.path().join("schemas/mineru/content")));
    assert_eq!(changed.len(), initial.len() + 1);
    std::fs::write(&added, b"{\"type\":\"string\"}").expect("change schema");
    assert!(coordinator::input_paths(directory.path()).expect("inputs").contains(&added));
    std::fs::remove_file(added).expect("remove schema");
    assert_eq!(coordinator::input_paths(directory.path()).expect("inputs"), initial);
    std::fs::remove_dir(directory.path().join("schemas/zotero")).expect("remove required input");
    let error = coordinator::input_paths(directory.path()).expect_err("missing required input");
    assert!(error.to_string().contains(&directory.path().join("schemas/zotero").display().to_string()));
}

#[test]
fn schema_codegen_changed_schema_content_changes_actual_output() {
    fn copy_tree(source: &std::path::Path, destination: &std::path::Path) {
        std::fs::create_dir_all(destination).expect("directory");
        for entry in std::fs::read_dir(source).expect("input directory") {
            let entry = entry.expect("entry");
            if entry.file_type().expect("type").is_dir() {
                copy_tree(&entry.path(), &destination.join(entry.file_name()));
            } else {
                std::fs::copy(entry.path(), destination.join(entry.file_name())).expect("copy schema");
            }
        }
    }
    let temporary = tempfile::tempdir().expect("temporary inputs");
    let inputs = temporary.path().join("schemas");
    let outputs = temporary.path().join("output");
    copy_tree(&root().join("schemas/mineru"), &inputs);
    std::fs::create_dir(&outputs).expect("outputs");
    let destination = outputs.join("content_list_v2.rs");
    crate::build_support::mineru::generate_types(&inputs, &destination).expect("baseline generator");
    let before = std::fs::read(&destination).expect("baseline");
    let path = inputs.join("content/paragraph.schema.json");
    let mut schema: Value = serde_json::from_slice(&std::fs::read(&path).expect("paragraph")).expect("JSON");
    schema["definitions"]["ParagraphContentType"]["enum"]
        .as_array_mut()
        .expect("run type enum")
        .push(json!("emphasis"));
    std::fs::write(path, serde_json::to_vec(&schema).expect("serialize")).expect("change source schema");
    crate::build_support::mineru::generate_types(&inputs, &destination).expect("changed generator");
    let after = std::fs::read(&destination).expect("changed output");
    assert_ne!(before, after, "changed input must regenerate actual parser output");
    let access = std::fs::read_to_string(outputs.join("mineru_access.rs")).expect("access output");
    assert!(access.contains("\"emphasis\""), "new enum wire value must reach the generated visitor");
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
    assert!(files.iter().any(|name| name == "zotero_source_projection.rs"));
    for file in files {
        assert_eq!(
            std::fs::read(first.path().join(&file)).expect("first"),
            std::fs::read(second.path().join(&file)).expect("second"),
            "{}",
            file.to_string_lossy()
        );
    }
}
