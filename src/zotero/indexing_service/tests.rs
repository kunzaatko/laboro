use std::num::NonZeroU64;

use super::IndexingSourceError;
use super::IndexingSourceReads;
use super::PAGE_LIMIT;
use crate::zotero::client::{Client, Source, no_throttle_no_backoff_policies};
use crate::zotero::driver::{LocalClient, RemoteClient};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, LibraryIdentity, LibraryType, ObjectVersion, ObservationSource, ResolvedParentItem,
    SourceOutcome, TitleSelector, ZoteroObservationIdentity,
};
use crate::zotero::service::ZoteroService;
use crate::zotero::{config::ZoteroConfig, transport::LAST_MODIFIED_VERSION_HEADER};
use serde_json::{Map, Value, json};

mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
use generated::MockServerExt;

fn config_at(url: &str) -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: url.parse().expect("valid base URL"),
        web_base_url: url.parse().expect("valid base URL"),
        api_key: None,
        library: LibraryIdentity::new(LibraryType::Users, 0),
    }
}

fn local_service(server: &httpmock::MockServer) -> ZoteroService<LocalClient> {
    let client = Client::new(Source::Local, &server.base_url(), &no_throttle_no_backoff_policies().local);
    ZoteroService::new(LocalClient::from_shared_client_for_tests(client), &config_at(&server.base_url()), 0)
}

fn remote_service(server: &httpmock::MockServer) -> ZoteroService<RemoteClient> {
    let client = Client::new(Source::Remote, &server.base_url(), &no_throttle_no_backoff_policies().remote);
    let mut config = config_at(&server.base_url());
    config.api_key = Some("test-api-key".to_owned());
    ZoteroService::new(RemoteClient::from_shared_client_for_tests(client), &config, 0)
}

fn mock_raw_item_get(server: &httpmock::MockServer, key: &str, body: &Value) {
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!("/users/0/items/{key}"));
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(body.to_string());
    });
}

fn join_json_objects(parts: impl IntoIterator<Item = Value>) -> Value {
    let mut object = Map::new();
    for part in parts {
        if let Value::Object(fields) = part {
            object.extend(fields);
        }
    }
    Value::Object(object)
}

fn raw_parent_item(collections: &[&str]) -> Value {
    let mut data = Map::new();
    for group in [
        json!({
            "key": "PARENTAB",
            "version": 8,
            "itemType": "journalArticle",
            "title": "Complete Parent",
            "abstractNote": "Abstract source",
            "shortTitle": "Short title",
            "publicationTitle": "Publication",
            "bookTitle": "Book title",
            "conferenceName": "Conference",
            "proceedingsTitle": "Proceedings",
            "university": "University",
            "publisher": "Publisher",
            "place": "Place",
            "date": "2024",
            "language": "en",
        }),
        json!({
            "volume": "12",
            "issue": "3",
            "pages": "1-9",
            "edition": "Second",
            "series": "Series",
            "seriesTitle": "Series title",
            "DOI": "10.1234/parent",
            "ISBN": "9780000000000",
            "ISSN": "0000-0000",
            "url": "https://example.test/parent",
            "rights": "CC BY",
            "archive": "Archive",
            "archiveLocation": "Box 3",
            "callNumber": "QA76.9",
            "libraryCatalog": "Catalog",
            "extra": "Approved extra",
        }),
        json!({
            "dateAdded": "2026-03-04T05:06:07Z",
            "dateModified": "2026-03-05T05:06:07Z",
            "accessDate": "not-approved",
            "citationKey": "not-approved",
            "md5": "not-model-facing",
            "mtime": 123,
            "unknownExtra": "not-retained"
        }),
        json!({
            "creators": [
                {"creatorType":"author","firstName":"Ada","lastName":"Lovelace"},
                {"creatorType":"editor","name":"Research Group"}
            ],
            "tags": [
                {"tag":"zeta","type":1},
                {"tag":"alpha","type":0},
                {"tag":"","type":0}
            ]
        }),
        json!({
            "relations": {
                "dc:relation": ["https://example.test/items/RELATED02", "https://example.test/items/RELATED01", "https://example.test/items/RELATED02"],
                "owl:sameAs": "https://example.test/items/SAME0001"
            }
        }),
    ] {
        if let Value::Object(fields) = group {
            data.extend(fields);
        }
    }
    data.insert("collections".into(), json!(collections));

    join_json_objects([
        json!({"key":"PARENTAB","version":8}),
        json!({
            "links": {
            "self": {"href":"https://api.zotero.org/users/0/items/PARENTAB","type":"application/json","length":321},
            "alternate": {"href":"https://example.test/parent","type":"text/html"},
            "up": {"href":"https://example.test/up","type":"application/json"}
            }
        }),
        Value::Object(Map::from_iter([("data".into(), Value::Object(data))])),
    ])
}

fn raw_attachment_item() -> Value {
    let data = join_json_objects([
        json!({
            "key": "ATTACHAB",
            "version": 11,
            "itemType": "attachment",
            "parentItem": "PARENTAB",
            "linkMode": "imported_file",
            "title": "Attachment title",
            "contentType": "application/pdf",
            "filename": "Report.pdf",
            "charset": "UTF-8",
        }),
        json!({
            "dateAdded": "2026-03-04T05:06:07Z",
            "dateModified": "2026-03-05T05:06:07Z",
            "tags": [{"tag":"scanned","type":0}],
            "relations": {
                "dc:relation": ["https://example.test/items/RELATED02", "https://example.test/items/RELATED01"],
                "owl:sameAs": "https://example.test/items/SAME0001"
            },
            "md5": "0123456789abcdef0123456789abcdef",
            "mtime": 123456,
            "accessDate": "not-approved"
        }),
    ]);
    join_json_objects([
        json!({"key":"ATTACHAB","version":11}),
        json!({
            "links": {
            "self": {"href":"https://api.zotero.org/users/0/items/ATTACHAB","type":"application/json"},
            "alternate": {"href":"https://example.test/attachment","type":"text/html"},
            "enclosure": {"href":"https://example.test/file.pdf","type":"application/pdf"}
            }
        }),
        Value::Object(Map::from_iter([("data".into(), data)])),
    ])
}

fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
    types::Item {
        data: types::ReadItemData {
            item_type: item_type.into(),
            key: Some(key.into()),
            title: Some(title.into()),
            version: Some(version),
            ..Default::default()
        },
        key: key.into(),
        version,
        ..Default::default()
    }
}

fn raw_attachment(key: &str, parent_key: &str, content_type: Option<&str>, link_mode: &str) -> Value {
    let mut item = raw_attachment_item();
    item["key"] = json!(key);
    item["data"]["key"] = json!(key);
    item["data"]["parentItem"] = json!(parent_key);
    item["data"]["linkMode"] = json!(link_mode);
    item["data"]["contentType"] = content_type.map_or(Value::Null, |value| json!(value));
    item
}

fn parent_with_selected_attachment(selected_attachment_key: Option<&str>) -> ResolvedParentItem {
    let version = ObjectVersion(8);
    ResolvedParentItem::new(
        "PARENTAB".to_owned(),
        version,
        ZoteroObservationIdentity::new(ObservationSource::Local, Some(version), None),
        serde_json::Value::Null,
        selected_attachment_key.map(str::to_owned),
    )
}

fn raw_parent_with_key(key: &str, title: &str) -> Value {
    let mut item = raw_parent_item(&[]);
    item["key"] = json!(key);
    item["data"]["key"] = json!(key);
    item["data"]["title"] = json!(title);
    item
}

// --- pure helpers ---

#[test]
fn normalization_applies_nfc_whitespace_and_default_case_folding() {
    // NFC: composed e-acute vs decomposed
    let decomposed = "\u{0065}\u{0301}cole";
    let composed = "\u{00e9}cole";
    assert_eq!(TitleSelector::normalize(decomposed), TitleSelector::normalize(composed));
    // default case folding: ß folds to ss
    assert_eq!(TitleSelector::normalize("Straße").normalized, "strasse");
    // whitespace: trim + interior run collapse
    assert_eq!(TitleSelector::normalize("  a\t\tb  ").normalized, "a b");
    // punctuation and accents preserved
    assert_eq!(TitleSelector::normalize("Ünït—Test!").normalized, "ünït—test!");
}

#[test]
fn title_comparison_uses_the_normalized_forms() {
    let selector = TitleSelector::normalize("École Series");
    assert!(selector.matches("école SERIES"));
    assert!(selector.matches("\u{0045}\u{0301}cole\u{00a0}series"));
    assert!(!selector.matches("Ecole Series"));
}

#[test]
fn selector_classification_routes_keys_and_titles() {
    assert_eq!(ItemSelector::parse("ABCD2345"), ItemSelector::Key("ABCD2345".to_owned()));
    let routed = ItemSelector::parse("A Distributed Ledger");
    assert_eq!(routed, ItemSelector::CitationKeyOrTitle("A Distributed Ledger".to_owned()));
    assert!(!routed.is_empty());
    assert!(ItemSelector::parse(" \t\u{a0}").is_empty());
}

#[test]
fn file_redirects_validate_scheme_and_path() {
    let path =
        crate::zotero::indexing_service::validate_file_redirect("file:///Users/test/Zotero/storage/ABCD1234/paper.pdf")
            .expect("valid file redirect");
    assert!(path.ends_with("paper.pdf"));
    assert!(crate::zotero::indexing_service::validate_file_redirect("http://evil/paper.pdf").is_err());
    assert!(crate::zotero::indexing_service::validate_file_redirect("not a url").is_err());
}

// --- SDK-backed reads over httpmock ---

#[tokio::test]
async fn title_resolution_pages_all_results_and_matches_exactly() {
    let server = httpmock::MockServer::start();
    let page_one = vec![item("AAAA2345", 1, "journalArticle", "Something Else")];
    let page_two = vec![item("BBBB2345", 2, "book", "Distributed")];
    mock_citation_key_search(&server, "distributed", Vec::new());
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .q("distributed")
            .qmode(types::ItemSearchMode::TitleCreatorYear)
            .start(0)
            .limit(NonZeroU64::new(100).expect("non-zero"))
            .zotero_api_version(3);
        then.ok(&page_one.into()).into_inner().header("Total-Results", "2").header(LAST_MODIFIED_VERSION_HEADER, "5");
    });
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .q("distributed")
            .qmode(types::ItemSearchMode::TitleCreatorYear)
            .start(1)
            .limit(NonZeroU64::new(100).expect("non-zero"))
            .zotero_api_version(3);
        then.ok(&page_two.into()).into_inner().header("Total-Results", "2").header(LAST_MODIFIED_VERSION_HEADER, "5");
    });
    // direct lookup for the resolved match
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"BBBB2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&item("BBBB2345", 2, "book", "Distributed")).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "5");
    });

    // Web listings are paged; the local API is read unpaged.
    let service = remote_service(&server);
    let resolved = service.resolve_parent_item(&ItemSelector::parse("distributed")).await.expect("unique title match");
    assert_eq!(resolved.key, "BBBB2345");
    assert_eq!(resolved.title(), Some("Distributed"));
    assert_eq!(resolved.version, ObjectVersion(2));
}

#[tokio::test]
async fn raw_item_projection_rejects_negative_or_contradictory_envelope_identity() {
    let server = httpmock::MockServer::start();
    let mut negative = raw_parent_item(&[]);
    negative["key"] = json!("NEGVER23");
    negative["version"] = json!(-1);
    negative["data"]["key"] = json!("NEGVER23");
    negative["data"]["version"] = json!(-1);
    mock_raw_item_get(&server, "NEGVER23", &negative);

    let mut key_mismatch = raw_parent_item(&[]);
    key_mismatch["key"] = json!("BADKEY23");
    key_mismatch["data"]["key"] = json!("GHER2345");
    mock_raw_item_get(&server, "BADKEY23", &key_mismatch);

    let mut version_mismatch = raw_parent_item(&[]);
    version_mismatch["key"] = json!("VERC2345");
    version_mismatch["data"]["key"] = json!("VERC2345");
    version_mismatch["data"]["version"] = json!(9);
    mock_raw_item_get(&server, "VERC2345", &version_mismatch);

    let service = local_service(&server);
    for key in ["NEGVER23", "BADKEY23", "VERC2345"] {
        assert!(
            matches!(
                service.resolve_parent_item(&ItemSelector::Key(key.into())).await,
                Err(IndexingSourceError::Decode(_))
            ),
            "invalid envelope identity for {key} must fail before projection"
        );
    }
}

#[tokio::test]
async fn attachment_metadata_resolution_returns_all_pdf_metadata_without_resolving_bytes() {
    let server = httpmock::MockServer::start();
    let mut invalid_digest = raw_attachment("BADMD501", "PARENTAB", Some("application/pdf"), "imported_file");
    invalid_digest["data"]["md5"] = json!("not-an-md5");
    let first_page = json!([
        raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file"),
        raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_url"),
        raw_attachment("HTML0001", "PARENTAB", Some("text/html"), "linked_url"),
        raw_attachment("NOMIME01", "PARENTAB", None, "imported_file"),
        invalid_digest
    ]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment")
            .query_param("start", "0");
        then.status(200)
            .header("Total-Results", "6")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(first_page.to_string());
    });
    let second_page = json!([raw_attachment("PDF00003", "PARENTAB", Some("application/pdf"), "imported_file")]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment")
            .query_param("start", "5");
        then.status(200)
            .header("Total-Results", "6")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(second_page.to_string());
    });
    let file_probes = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path_matches(
            regex::Regex::new(r"^/users/0/items/(BADMD501|PDF00001|PDF00002|PDF00003|HTML0001|NOMIME01)/file$")
                .expect("valid regex"),
        );
        then.status(404);
    });

    let service = local_service(&server);
    let resolutions = service
        .resolve_attachment_metadata(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(None),
        )
        .await
        .expect("metadata is available independent of local bytes");
    assert_eq!(
        resolutions.iter().map(|resolution| resolution.key.as_str()).collect::<Vec<_>>(),
        ["BADMD501", "HTML0001", "NOMIME01", "PDF00001", "PDF00002", "PDF00003"]
    );
    assert_eq!(
        resolutions.iter().filter(|resolution| resolution.result.is_ok()).count(),
        3,
        "all compatible PDFs across pages are returned independently"
    );
    for resolution in resolutions.iter().filter(|resolution| resolution.result.is_err()) {
        if resolution.key == "BADMD501" {
            assert!(matches!(&resolution.result, Err(IndexingSourceError::Decode(_))));
        } else {
            assert!(matches!(
                &resolution.result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment { .. }
                })
            ));
        }
    }
    file_probes.assert_calls(0);
}

#[tokio::test]
async fn raw_child_metadata_distinguishes_unknown_fields_from_removal_proof() {
    use super::AttachmentMetadataResolution;

    fn outcome_for<'a>(items: &'a [AttachmentMetadataResolution], key: &str) -> &'a SourceOutcome {
        let resolution = items.iter().find(|item| item.key == key).expect("resolution exists");
        match &resolution.result {
            Err(IndexingSourceError::SourceUnavailable {
                outcome,
            }) => outcome,
            other => panic!("expected a structured source outcome for {key}, got {other:?}"),
        }
    }

    let server = httpmock::MockServer::start();
    let mut missing_parent = raw_attachment("NPRN2345", "PARENTAB", Some("application/pdf"), "imported_file");
    missing_parent["data"]["parentItem"] = Value::Null;
    let malformed_parent = raw_attachment("BADPAR23", "not-a-key", Some("application/pdf"), "imported_file");
    let different_parent = raw_attachment("DETACH01", "OTHERPAR", Some("application/pdf"), "imported_file");
    let missing_mime = raw_attachment("NOMIME01", "PARENTAB", None, "imported_file");
    let invalid_mime = raw_attachment("BADMIME1", "PARENTAB", Some("not-a-valid-mime"), "imported_file");
    let known_non_pdf = raw_attachment("TEXTPLN1", "PARENTAB", Some("text/plain"), "imported_file");
    let mut trashed = raw_attachment("TRASHED1", "PARENTAB", Some("application/pdf"), "imported_file");
    trashed["data"]["deleted"] = json!(true);
    let mut changed_type = raw_attachment("NONTYPE1", "PARENTAB", Some("application/pdf"), "imported_file");
    changed_type["data"]["itemType"] = json!("journalArticle");
    let mut unknown_type = raw_attachment("UNKNOWN1", "PARENTAB", Some("application/pdf"), "imported_file");
    unknown_type["data"]["itemType"] = json!("unknownFutureKind");
    unknown_type["data"]["deleted"] = json!(true);
    let mut invalid_envelope = raw_attachment("BADVER01", "PARENTAB", Some("application/pdf"), "imported_file");
    invalid_envelope["data"]["version"] = json!(99);
    invalid_envelope["data"]["deleted"] = json!(true);
    mock_raw_item_get(&server, "NPRN2345", &missing_parent);
    mock_raw_item_get(&server, "BADPAR23", &malformed_parent);
    let children = json!([
        missing_parent,
        malformed_parent,
        different_parent,
        missing_mime,
        invalid_mime,
        known_non_pdf,
        trashed,
        changed_type,
        unknown_type,
        invalid_envelope
    ]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment")
            .query_param("start", "0");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(children.to_string());
    });

    let service = local_service(&server);
    let resolutions = service
        .resolve_attachment_metadata(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(None),
        )
        .await
        .expect("one malformed/unknown child does not abort metadata enumeration");

    for key in ["NPRN2345", "BADPAR23", "UNKNOWN1"] {
        let outcome = outcome_for(&resolutions, key);
        assert!(matches!(outcome, SourceOutcome::RetryablyUnavailable { .. }), "{key}: {outcome:?}");
    }
    for key in ["DETACH01", "NOMIME01", "BADMIME1", "TEXTPLN1", "NONTYPE1", "TRASHED1"] {
        let outcome = outcome_for(&resolutions, key);
        assert!(matches!(outcome, SourceOutcome::IncompatibleAttachment { .. }), "{key}: {outcome:?}");
    }
    assert!(matches!(
        &resolutions.iter().find(|item| item.key == "BADVER01").expect("envelope row").result,
        Err(IndexingSourceError::Decode(_))
    ));
    let result = service.resolve_parent_item(&ItemSelector::Key("BADPAR23".to_owned())).await;
    assert!(
        matches!(
            &result,
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable { .. }
            })
        ),
        "{result:?}"
    );
    // An attachment without any parent is a standalone target, its own parent.
    let standalone = service.resolve_parent_item(&ItemSelector::Key("NPRN2345".to_owned())).await.expect("standalone");
    assert!(standalone.is_standalone_attachment());
}

#[tokio::test]
async fn metadata_resolution_keeps_only_the_pinned_attachment_when_siblings_exist() {
    let server = httpmock::MockServer::start();
    let children = json!([
        raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file"),
        raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_file")
    ]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
    });

    let service = local_service(&server);
    let resolutions = service
        .resolve_attachment_metadata(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(Some("PDF00002")),
        )
        .await
        .expect("pinned metadata resolves");
    assert_eq!(resolutions.len(), 1);
    assert_eq!(resolutions[0].key, "PDF00002");
    assert!(resolutions[0].result.is_ok());
}

#[tokio::test]
async fn metadata_resolution_keeps_missing_pin_as_an_explicit_outcome() {
    let server = httpmock::MockServer::start();
    let children = json!([raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file")]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
    });

    let service = local_service(&server);
    let resolutions = service
        .resolve_attachment_metadata(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(Some("PDF00002")),
        )
        .await
        .expect("a missing pin is represented per target");
    assert_eq!(resolutions.len(), 1);
    assert_eq!(resolutions[0].key, "PDF00002");
    assert!(matches!(
        &resolutions[0].result,
        Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable { .. }
        })
    ));
}

#[tokio::test]
async fn fresh_pinned_attachment_metadata_confirms_detachment_without_sibling_fallback() {
    let server = httpmock::MockServer::start();
    let children = json!([raw_attachment("PDF00002", "OTHERPAR", Some("application/pdf"), "imported_file")]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
    });

    let service = local_service(&server);
    let resolutions = service
        .resolve_attachment_metadata(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(Some("PDF00002")),
        )
        .await
        .expect("detachment is a per-target outcome");
    assert_eq!(resolutions.len(), 1);
    assert_eq!(resolutions[0].key, "PDF00002");
    assert!(matches!(
        &resolutions[0].result,
        Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::IncompatibleAttachment { .. }
        })
    ));
}

#[tokio::test]
async fn stored_and_linked_attachment_modes_follow_local_and_web_byte_policy() {
    let server = httpmock::MockServer::start();
    let children = json!([
        raw_attachment("IMPFILE1", "PARENTAB", Some("application/pdf"), "imported_file"),
        raw_attachment("IMPURL01", "PARENTAB", Some("application/pdf"), "imported_url"),
        raw_attachment("LINKFL01", "PARENTAB", Some("application/pdf"), "linked_file"),
        raw_attachment("LINKURL1", "PARENTAB", Some("application/pdf"), "linked_url")
    ]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
    });
    let stored = tempfile::NamedTempFile::new().expect("temp file");
    let stored_url = reqwest::Url::from_file_path(stored.path()).expect("file url").to_string();
    let local_probes = server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path_matches(
            regex::Regex::new(r"^/users/0/items/(IMPFILE1|IMPURL01|LINKFL01|LINKURL1)/file$").expect("valid regex"),
        );
        then.status(302).header("Location", stored_url.clone());
    });

    let library = LibraryIdentity::new(LibraryType::Users, 0);
    let parent = parent_with_selected_attachment(None);
    let local = local_service(&server);
    let metadata = local.resolve_attachment_metadata(library, &parent).await.expect("all attachment metadata resolves");
    for resolution in &metadata {
        let metadata = resolution.result.as_ref().expect("PDF metadata is valid");
        let result = local.resolve_attachment_bytes(metadata).await;
        match resolution.key.as_str() {
            "IMPFILE1" | "IMPURL01" | "LINKFL01" => {
                assert!(matches!(
                    result.expect("local file redirect resolves").source,
                    AttachmentSource::LocalStored { .. }
                ));
            }
            "LINKURL1" => assert!(matches!(
                result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment { .. }
                })
            )),
            other => panic!("unexpected attachment key {other}"),
        }
    }
    local_probes.assert_calls(3);

    let remote = remote_service(&server);
    for resolution in &metadata {
        let metadata = resolution.result.as_ref().expect("PDF metadata is valid");
        let result = remote.resolve_attachment_bytes(metadata).await;
        match resolution.key.as_str() {
            "IMPFILE1" | "IMPURL01" => assert!(matches!(
                result.expect("stored Web bytes are deferred").source,
                AttachmentSource::WebBinary { .. }
            )),
            "LINKFL01" => assert!(matches!(
                result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::NotConfigured
                })
            )),
            "LINKURL1" => assert!(matches!(
                result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment { .. }
                })
            )),
            other => panic!("unexpected attachment key {other}"),
        }
    }
    local_probes.assert_calls(3);
}

#[tokio::test]
async fn web_binary_stream_returns_plain_bytes_from_raw_response() {
    use futures::StreamExt;

    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/PDF22222/file");
        then.status(200).header("Content-Type", "application/pdf").body("%PDF-data");
    });
    let service = remote_service(&server);
    let stream = service.open_web_binary_stream("PDF22222").await.expect("authenticated Web binary stream opens");
    let chunks = stream.collect::<Vec<_>>().await;
    let bytes = chunks.into_iter().collect::<Result<Vec<_>, _>>().expect("stream chunks contain bytes");
    assert_eq!(bytes.concat(), b"%PDF-data");
}

#[tokio::test]
async fn ambiguous_titles_fail_with_disambiguators() {
    let server = httpmock::MockServer::start();
    let mut creators_one = Vec::new();
    let mut creator = types::Creator {
        creator_type: "author".into(),
        first_name: None,
        last_name: None,
        name: Some("A. Author".into()),
    };
    creators_one.push(creator.clone());
    creator.name = Some("B. Author".into());
    let page = vec![
        {
            let mut first = item("AAAA2345", 1, "journalArticle", "Twins");
            first.data.creators = creators_one.clone();
            first.data.date = Some("2020".into());
            first
        },
        {
            let mut second = item("BBBB2345", 2, "book", "Twins");
            second.data.creators = vec![creator];
            second.data.date = Some("2021".into());
            second
        },
    ];
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .q("twins")
            .qmode(types::ItemSearchMode::TitleCreatorYear)
            .zotero_api_version(3);
        then.ok(&page.into()).into_inner().header("Total-Results", "2");
    });
    mock_citation_key_search(&server, "twins", Vec::new());

    let service = local_service(&server);
    let error = service.resolve_parent_item(&ItemSelector::parse("twins")).await.expect_err("ambiguity must fail");
    match error {
        crate::zotero::indexing_service::IndexingSourceError::AmbiguousTitle {
            count,
            candidates,
            ..
        } => {
            assert_eq!(count, 2);
            assert_eq!(candidates.len(), 2);
            assert!(candidates[0].creators.contains("A. Author"));
            assert!(candidates[1].creators.contains("B. Author"));
            assert_eq!(candidates[0].date, "2020");
            assert_eq!(candidates[1].date, "2021");
        }
        other => panic!("expected ambiguity, got {other:?}"),
    }
}

/// Answers the `everything` quick search for `query` with `items` (one page).
fn mock_citation_key_search(server: &httpmock::MockServer, query: &str, items: Vec<types::Item>) {
    let total = items.len().to_string();
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .q(query)
            .qmode(types::ItemSearchMode::Everything)
            .zotero_api_version(3);
        then.ok(&items.into()).into_inner().header("Total-Results", total.as_str());
    });
}

/// Answers the `titleCreatorYear` search for `query` with `items` (one page).
fn mock_title_search<'a>(server: &'a httpmock::MockServer, query: &str, items: Vec<types::Item>) -> httpmock::Mock<'a> {
    let total = items.len().to_string();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("q", query)
            .query_param("qmode", "titleCreatorYear");
        then.status(200)
            .header("Total-Results", total.as_str())
            .header("Content-Type", "application/json")
            .json_body(serde_json::to_value(items).expect("serialize title results"));
    })
}

fn cited(key: &str, title: &str, citation_key: &str) -> types::Item {
    let mut item = item(key, 1, "journalArticle", title);
    item.data.citation_key = Some(citation_key.into());
    item
}

#[tokio::test]
async fn a_citation_key_selects_the_one_top_level_item_that_has_exactly_it() {
    let server = httpmock::MockServer::start();
    let mut attachment = cited("CHLD2345", "Full text", "smith2023optics");
    attachment.data.item_type = "attachment".into();
    attachment.data.parent_item = Some("CITE2345".into());
    mock_citation_key_search(
        &server,
        "smith2023optics",
        vec![
            cited("CASE2345", "Other case", "Smith2023optics"),
            cited("LONG2345", "Longer key", "smith2023opticsb"),
            attachment,
            cited("CITE2345", "Optics", "smith2023optics"),
        ],
    );
    let titles = mock_title_search(&server, "smith2023optics", Vec::new());

    let resolved = local_service(&server)
        .resolve_parent_item(&ItemSelector::parse("smith2023optics"))
        .await
        .expect("one item has the citation key");
    assert_eq!(resolved.key, "CITE2345");
    assert_eq!(resolved.title(), Some("Optics"));
    titles.assert_calls(0);
}

#[tokio::test]
async fn a_citation_key_of_several_items_fails_naming_them() {
    let server = httpmock::MockServer::start();
    mock_citation_key_search(
        &server,
        "smith2023",
        vec![cited("FRST2345", "First paper", "smith2023"), cited("SCND2345", "Second paper", "smith2023")],
    );

    let error = local_service(&server)
        .resolve_parent_item(&ItemSelector::parse("smith2023"))
        .await
        .expect_err("a shared citation key is ambiguous");
    assert!(matches!(error, IndexingSourceError::AmbiguousCitationKey { .. }));
    let message = error.to_string();
    for named in ["FRST2345", "First paper", "SCND2345", "Second paper"] {
        assert!(message.contains(named), "{named} missing from {message}");
    }
}

#[tokio::test]
async fn a_value_no_item_has_as_citation_key_is_matched_as_a_title() {
    let server = httpmock::MockServer::start();
    mock_citation_key_search(&server, "Optics", Vec::new());
    mock_title_search(&server, "optics", vec![item("TITL2345", 1, "journalArticle", "Optics")]);

    let resolved =
        local_service(&server).resolve_parent_item(&ItemSelector::parse("Optics")).await.expect("title match");
    assert_eq!(resolved.key, "TITL2345");
}

#[tokio::test]
async fn search_hits_whose_citation_key_differs_are_not_selected() {
    let server = httpmock::MockServer::start();
    // The value only occurs in another field and in a longer citation key.
    let mut mentioned = item("MENT2345", 1, "journalArticle", "On smith2023");
    mentioned.data.abstract_note = Some("Extends smith2023.".into());
    mock_citation_key_search(&server, "smith2023", vec![mentioned, cited("LONG2345", "Longer key", "smith2023a")]);
    mock_title_search(&server, "smith2023", Vec::new());

    let error = local_service(&server)
        .resolve_parent_item(&ItemSelector::parse("smith2023"))
        .await
        .expect_err("no item has the citation key or the title");
    assert!(matches!(error, IndexingSourceError::ParentNotFound));
}

#[tokio::test]
async fn collection_name_resolution_pages_exact_matches_and_reports_stable_ambiguity() {
    let server = httpmock::MockServer::start();
    let first = serde_json::to_value(collection("COLL0001", "Research", None)).expect("serialize collection");
    let second = serde_json::to_value(collection("COLL0002", "Research", None)).expect("serialize collection");
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/collections").query_param("start", "0");
        then.status(200)
            .header("Total-Results", "2")
            .header("Content-Type", "application/json")
            .body(json!([first]).to_string());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/collections").query_param("start", "1");
        then.status(200)
            .header("Total-Results", "2")
            .header("Content-Type", "application/json")
            .body(json!([second]).to_string());
    });

    let service = local_service(&server);
    let error = service
        .resolve_collection_parents_by_name("Research")
        .await
        .expect_err("exact duplicate names across pages are ambiguous");
    assert!(matches!(
        error,
        IndexingSourceError::AmbiguousCollection {
            name,
            candidates
        } if name == "Research" && candidates == ["COLL0001", "COLL0002"]
    ));
}

#[tokio::test]
async fn all_parent_enumeration_pages_and_curates_top_level_items() {
    let server = httpmock::MockServer::start();
    let first = raw_parent_with_key("PARENTAB", "First parent");
    let second = raw_parent_with_key("PARENTXY", "Second parent");
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("start", "0");
        then.status(200)
            .header("Total-Results", "2")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([first]).to_string());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("start", "1");
        then.status(200)
            .header("Total-Results", "2")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([second]).to_string());
    });

    let service = local_service(&server);
    let parents = service.resolve_all_parent_items().await.expect("all parent pages resolve");
    assert_eq!(parents.iter().map(|parent| parent.key.as_str()).collect::<Vec<_>>(), ["PARENTAB", "PARENTXY"]);
    assert_eq!(parents[0].title(), Some("First parent"));
    assert_eq!(parents[1].title(), Some("Second parent"));
}

#[tokio::test]
async fn standalone_pdf_attachments_are_their_own_parent() {
    let standalone = |key: &str, content_type: &str| {
        let mut item = raw_attachment(key, "PARENTAB", Some(content_type), "imported_file");
        item["data"].as_object_mut().expect("object").remove("parentItem");
        item
    };
    let server = httpmock::MockServer::start();
    let pdf = standalone("ALNEPDF2", "application/pdf");
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("start", "0");
        then.status(200)
            .header("Total-Results", "3")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(
                json!([raw_parent_with_key("PARENTAB", "Regular"), pdf, standalone("ALNEPNG2", "image/png")])
                    .to_string(),
            );
    });
    mock_raw_item_get(&server, "ALNEPDF2", &pdf);

    let service = local_service(&server);
    let parents = service.resolve_all_parent_items().await.expect("listing resolves");
    assert_eq!(parents.iter().map(|parent| parent.key.as_str()).collect::<Vec<_>>(), ["PARENTAB", "ALNEPDF2"]);
    let alone = &parents[1];
    assert!(alone.is_standalone_attachment());
    assert!(!parents[0].is_standalone_attachment());
    assert_eq!(alone.title(), Some("Attachment title"), "parent data is the attachment's own data");

    let resolutions = service
        .resolve_attachment_metadata(LibraryIdentity::new(LibraryType::Users, 0), alone)
        .await
        .expect("standalone metadata resolves");
    assert_eq!(resolutions.len(), 1);
    let metadata = resolutions[0].result.as_ref().expect("compatible PDF");
    assert_eq!((metadata.key.as_str(), metadata.parent_key.as_str()), ("ALNEPDF2", "ALNEPDF2"));
}

#[tokio::test]
async fn collection_selection_reads_one_listing_per_reached_collection() {
    let server = httpmock::MockServer::start();
    // STEM -> CHLD -> GRND, and GRND claims STEM as its child again (cycle); OTHR is unrelated.
    let collections = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/collections").query_param_missing("limit");
        then.status(200).header("Content-Type", "application/json").json_body(json!([
            collection("STEM2345", "Root Collection", Some("GRND2345")),
            collection("CHLD2345", "Child Collection", Some("STEM2345")),
            collection("GRND2345", "Grandchild", Some("CHLD2345")),
            collection("OTHR2345", "Other", None),
        ]));
    });
    let member = {
        let mut parent = item("DCMT2345", 4, "journalArticle", "Deep Item");
        parent.data.collections = vec!["GRND2345".into(), "STEM2345".into()];
        serde_json::to_value(parent).expect("serialize item")
    };
    let mut note = raw_attachment("NOTE2345", "DCMT2345", None, "imported_file");
    note["data"]["itemType"] = json!("note");
    let listing = |key: &str, body: Value| {
        server.mock(move |when, then| {
            when.method(httpmock::Method::GET)
                .path(format!("/users/0/collections/{key}/items"))
                .query_param_missing("limit");
            then.status(200).header("Content-Type", "application/json").json_body(body);
        })
    };
    let grandchild = listing(
        "GRND2345",
        json!([member, raw_attachment("ATTACH34", "DCMT2345", Some("application/pdf"), "imported_file"), note]),
    );
    let root = listing("STEM2345", json!([member]));
    let child = listing("CHLD2345", json!([]));
    let per_item = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path_matches(regex::Regex::new("^/users/0/items").expect("regex"));
        then.status(500);
    });
    let per_collection = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path_matches(regex::Regex::new("^/users/0/collections/[A-Z0-9]{8}($|/collections)").expect("regex"));
        then.status(500);
    });

    let service = local_service(&server);
    let resolved =
        service.resolve_collection_parents_by_name("STEM2345").await.expect("traversal succeeds through the cycle");
    assert_eq!(resolved.len(), 1, "the member of two collections resolves once");
    assert_eq!(resolved[0].key, "DCMT2345");
    assert_eq!(resolved[0].data["collections"], json!(["GRND2345", "STEM2345"]), "collections are carried as keys");
    let attachments = service
        .resolve_attachment_metadata(LibraryIdentity::new(LibraryType::Users, 0), &resolved[0])
        .await
        .expect("listed attachments resolve");
    assert_eq!(attachments.iter().map(|resolution| resolution.key.as_str()).collect::<Vec<_>>(), ["ATTACH34"]);
    assert!(attachments[0].result.is_ok(), "the listed PDF curates against its parent");

    collections.assert_calls(1);
    for listing in [grandchild, root, child] {
        listing.assert_calls(1);
    }
    per_item.assert_calls(0);
    per_collection.assert_calls(0);
}

#[tokio::test]
async fn web_collection_listing_pages_before_traversal() {
    let server = httpmock::MockServer::start();
    // The first page is full, so the deep child on the second page is reached only if paging
    // continues.
    let mut page1 = vec![collection("TRUNK234", "Root Collection", None)];
    page1.extend(
        (1..u64::from(PAGE_LIMIT))
            .map(|i| collection(&canonical_test_key(i as usize), &format!("Child {i}"), Some("TRUNK234"))),
    );
    let deep_child_key = canonical_test_key(u64::from(PAGE_LIMIT) as usize + 1);
    let page2 = vec![collection(&deep_child_key, "Deep Child", Some("TRUNK234"))];
    let page1_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("start", "0")
            .query_param("limit", PAGE_LIMIT.to_string());
        then.status(200).header("Content-Type", "application/json").json_body(json!(page1));
    });
    let page2_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("start", PAGE_LIMIT.to_string())
            .query_param("limit", PAGE_LIMIT.to_string());
        then.status(200).header("Content-Type", "application/json").json_body(json!(page2));
    });
    let mut deep_item = item("DEEP2234", 5, "journalArticle", "Deep Item");
    deep_item.data.collections = vec![deep_child_key.clone()];
    // Definition order matters: the first matching mock serves.
    let deep = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path(format!("/users/0/collections/{deep_child_key}/items"));
        then.status(200).header("Content-Type", "application/json").json_body(json!([deep_item]));
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path_matches(regex::Regex::new("^/users/0/collections/[A-Z0-9]{8}/items$").expect("regex"));
        then.status(200).header("Content-Type", "application/json").json_body(json!([]));
    });

    let service = remote_service(&server);
    let resolved = service
        .resolve_collection_parents_by_name("TRUNK234")
        .await
        .expect("traversal resolves across both collection pages");
    page1_mock.assert();
    page2_mock.assert();
    deep.assert();
    assert_eq!(resolved.len(), 1, "the deep item resolves exactly once");
    assert_eq!(resolved[0].key, "DEEP2234");
    assert_eq!(resolved[0].data["collections"], json!([deep_child_key]));
}

#[tokio::test]
async fn whole_library_listing_carries_child_attachments() {
    let server = httpmock::MockServer::start();
    let mut note = raw_attachment("NOTE2345", "PARENTAB", None, "imported_file");
    note["data"]["itemType"] = json!("note");
    let listing = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param_missing("limit");
        then.status(200)
            .header("Total-Results", "3")
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .json_body(json!([
                raw_parent_with_key("PARENTAB", "Regular"),
                raw_attachment("ATTACHAB", "PARENTAB", Some("application/pdf"), "imported_file"),
                note
            ]));
    });
    let per_item = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path_matches(regex::Regex::new("^/users/0/items/").expect("regex"));
        then.status(500);
    });

    let service = local_service(&server);
    let parents = service.resolve_all_parent_items().await.expect("listing resolves");
    assert_eq!(parents.iter().map(|parent| parent.key.as_str()).collect::<Vec<_>>(), ["PARENTAB"]);
    let attachments = service
        .resolve_attachment_metadata(LibraryIdentity::new(LibraryType::Users, 0), &parents[0])
        .await
        .expect("listed attachments resolve");
    assert_eq!(attachments.iter().map(|resolution| resolution.key.as_str()).collect::<Vec<_>>(), ["ATTACHAB"]);
    assert!(attachments[0].result.is_ok());
    listing.assert_calls(1);
    per_item.assert_calls(0);
}

#[tokio::test]
async fn attachments_listed_by_another_source_are_read_again() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items");
        then.status(200).header("Content-Type", "application/json").json_body(json!([
            raw_parent_with_key("PARENTAB", "Regular"),
            raw_attachment("ATTACHAB", "PARENTAB", Some("application/pdf"), "imported_file")
        ]));
    });
    let children = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/PARENTAB/children");
        then.status(200).header("Content-Type", "application/json").json_body(json!([raw_attachment(
            "ATTACHAB",
            "PARENTAB",
            Some("application/pdf"),
            "imported_file"
        )]));
    });

    // A parent listed by the web service, resolved by the local one (the driver's fallback
    // path), lists its children itself instead of trusting another source's listing.
    let parents = remote_service(&server).resolve_all_parent_items().await.expect("listing resolves");
    let attachments = local_service(&server)
        .resolve_attachment_metadata(LibraryIdentity::new(LibraryType::Users, 0), &parents[0])
        .await
        .expect("children resolve");
    assert_eq!(attachments.len(), 1);
    children.assert_calls(1);
}

#[tokio::test]
async fn item_keys_are_read_in_batches_with_attachment_parents_and_missing_keys() {
    let server = httpmock::MockServer::start();
    let first = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB,MISSING2,ATTACHAB");
        then.status(200).header("Content-Type", "application/json").json_body(json!([
            raw_parent_with_key("PARENTAB", "First"),
            raw_attachment("ATTACHAB", "PRNT0002", Some("application/pdf"), "imported_file"),
            // The local API also returns children of the requested keys.
            raw_attachment("CHILD234", "PARENTAB", Some("application/pdf"), "imported_file")
        ]));
    });
    let parents = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PRNT0002");
        then.status(200)
            .header("Content-Type", "application/json")
            .json_body(json!([raw_parent_with_key("PRNT0002", "Second")]));
    });
    let keys = ["PARENTAB", "MISSING2", "ATTACHAB"].map(str::to_owned);

    let resolved = local_service(&server).resolve_parent_keys(&keys).await.expect("batch reads succeed");
    first.assert_calls(1);
    parents.assert_calls(1);
    assert_eq!(resolved.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), keys);
    let parent = resolved[0].1.as_ref().expect("a regular item is its own parent");
    assert_eq!((parent.key.as_str(), parent.selected_attachment_key.as_deref()), ("PARENTAB", None));
    assert!(matches!(
        &resolved[1].1,
        Err(IndexingSourceError::Read(crate::zotero::contracts::ReadError(
            crate::zotero::transport::ZoteroApiError::Api {
                status: 404,
                ..
            }
        )))
    ));
    let pinned = resolved[2].1.as_ref().expect("an attachment key resolves to its parent");
    assert_eq!((pinned.key.as_str(), pinned.selected_attachment_key.as_deref()), ("PRNT0002", Some("ATTACHAB")));
}

#[tokio::test]
async fn item_keys_are_read_fifty_at_a_time() {
    let server = httpmock::MockServer::start();
    let reads = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param_exists("itemKey");
        then.status(200).header("Content-Type", "application/json").json_body(json!([]));
    });
    let keys: Vec<String> = (1..=120).map(canonical_test_key).collect();
    let resolved = remote_service(&server).resolve_parent_keys(&keys).await.expect("batch reads succeed");
    reads.assert_calls(3);
    assert_eq!(resolved.len(), 120);
    assert!(resolved.iter().all(|(_, result)| result.is_err()), "absent keys are not found");
}

fn collection(key: &str, name: &str, parent: Option<&str>) -> types::Collection {
    types::Collection {
        data: types::CollectionData {
            key: Some(key.into()),
            name: name.into(),
            parent_collection: parent.map(|parent| types::CollectionDataParentCollection::String(parent.into())),
            version: Some(3),
            ..Default::default()
        },
        key: key.into(),
        version: 3,
        ..Default::default()
    }
}

/// Canonical 8-character key for a test index, base-32 encoded over the
/// Zotero key alphabet (which excludes `0`, `1`, and `O`) so keys stay
/// resolvable by the generated SDK key types.
fn canonical_test_key(mut n: usize) -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHIJKLMNPQRSTUVWXYZ";
    let mut key = String::with_capacity(8);
    for _ in 0..8 {
        key.push(ALPHABET[n % ALPHABET.len()] as char);
        n /= ALPHABET.len();
    }
    key
}

#[tokio::test]
async fn local_file_probe_classifies_redirects_and_missing_files() {
    let server = httpmock::MockServer::start();
    // A REAL existing local file: the probe validates existence outside
    // the async worker before returning a local-stored source.
    let existing = tempfile::NamedTempFile::new().expect("temp file");
    let existing_path = existing.path().to_owned();
    let file_url = reqwest::Url::from_file_path(&existing_path).expect("file url").as_str().to_owned();
    let file_mock = server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ATTACH34/file");
        then.status(302).header("Location", file_url.clone());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/GONE2345/file");
        then.status(404);
    });

    let service = local_service(&server);
    let path = service.probe_local_attachment_path("ATTACH34").await;
    file_mock.assert();
    let path = path.expect("redirect resolves to a local path");
    assert_eq!(path, existing_path, "the redirect resolves to the existing file");
    let outcome = service.probe_local_attachment_path("GONE2345").await.expect_err("404 is missing bytes");
    assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
}

#[tokio::test]
async fn local_file_probe_reports_missing_bytes_when_redirect_target_cannot_be_opened() {
    let server = httpmock::MockServer::start();
    // The redirect target exists but is not openable (mode 000):
    // `is_file()` alone would pass, while a real open(2) proves whether
    // this process can actually read the bytes.
    let unreadable = tempfile::NamedTempFile::new().expect("temp file");
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(unreadable.path()).expect("temp file metadata").permissions();
    permissions.set_mode(0o0);
    std::fs::set_permissions(unreadable.path(), permissions).expect("chmod 000");
    let file_url = reqwest::Url::from_file_path(unreadable.path()).expect("file url").as_str().to_owned();
    server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/LOCKD123/file");
        then.status(302).header("Location", file_url.clone());
    });

    let service = local_service(&server);
    let outcome = service
        .probe_local_attachment_path("LOCKD123")
        .await
        .expect_err("an unreadable redirect target has no readable bytes");
    assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
}

#[tokio::test]
async fn local_probe_classifies_a_dangling_redirect_as_missing_bytes() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/DANGL01/file");
        then.status(302).header("Location", "file:///definitely/not/present/paper.pdf");
    });
    let service = local_service(&server);
    let outcome = service
        .probe_local_attachment_path("DANGL01")
        .await
        .expect_err("a redirect to a nonexistent file is missing bytes");
    assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
}

#[tokio::test]
async fn a_collection_key_selects_that_collection_even_when_names_are_ambiguous() {
    let server = httpmock::MockServer::start();
    let first = serde_json::to_value(collection("RSCH2345", "Research", None)).expect("serialize collection");
    let second = serde_json::to_value(collection("RSCH2346", "Research", None)).expect("serialize collection");
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/collections");
        then.status(200)
            .header("Total-Results", "2")
            .header("Content-Type", "application/json")
            .body(json!([first, second]).to_string());
    });
    let children = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path_matches(regex::Regex::new("^/users/0/collections/RSCH2346/(collections|items)").expect("regex"));
        then.status(200).header("Total-Results", "0").header("Content-Type", "application/json").body("[]");
    });

    let service = local_service(&server);
    let parents = service.resolve_collection_parents_by_name("RSCH2346").await.expect("the key selects one collection");
    assert!(parents.is_empty());
    assert!(children.calls() >= 1, "the keyed collection was traversed");
}
