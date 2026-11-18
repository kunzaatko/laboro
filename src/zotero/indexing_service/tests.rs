use super::confirmed_trashed;
use std::collections::BTreeMap;
use std::num::NonZeroU64;

use super::IndexingSourceError;
use super::IndexingSourceReads;
use super::PAGE_LIMIT;
use super::{CollectionNode, membership_records};
use crate::zotero::client::{Client, Source, no_throttle_no_backoff_policies};
use crate::zotero::driver::{Authenticated, LocalClient, RemoteClient};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, LibraryIdentity, LibraryType, ObjectVersion, ObservationSource,
    ParentPayloadFields, ResolvedParentItem, ServerId, SourceOutcome, TitleSelector, ZoteroObservationIdentity,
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
        local_base_url: url.to_owned(),
        web_base_url: url.to_owned(),
        api_key: None,
        library: LibraryIdentity::new(LibraryType::Users, 0),
    }
}

fn local_service(server: &httpmock::MockServer) -> ZoteroService<LocalClient<crate::zotero::driver::Validated>> {
    let client = Client::new(Source::Local, &server.base_url(), &no_throttle_no_backoff_policies().local);
    ZoteroService::new(LocalClient::from_shared_client_for_tests(client), &config_at(&server.base_url()), 0)
}

fn remote_service(server: &httpmock::MockServer) -> ZoteroService<RemoteClient<Authenticated>> {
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

fn expected_parent_payload() -> Value {
    join_json_objects([
        json!({
            "key":"PARENTAB",
            "itemType":"journalArticle",
            "title":"Complete Parent",
            "abstractNote":"Abstract source",
            "shortTitle":"Short title",
            "publicationTitle":"Publication",
            "bookTitle":"Book title",
            "conferenceName":"Conference",
            "proceedingsTitle":"Proceedings",
            "university":"University",
            "publisher":"Publisher",
            "place":"Place",
            "date":"2024",
            "language":"en",
            "volume":"12",
            "issue":"3"
        }),
        json!({
            "pages":"1-9",
            "edition":"Second",
            "series":"Series",
            "seriesTitle":"Series title",
            "DOI":"10.1234/parent",
            "ISBN":"9780000000000",
            "ISSN":"0000-0000",
            "url":"https://example.test/parent",
            "rights":"CC BY",
            "archive":"Archive",
            "archiveLocation":"Box 3",
            "callNumber":"QA76.9",
            "libraryCatalog":"Catalog",
            "extra":"Approved extra",
            "version":8,
            "dateAdded":"2026-03-04T05:06:07Z",
            "dateModified":"2026-03-05T05:06:07Z"
        }),
        json!({
            "creators":[
                {"creatorType":"author","firstName":"Ada","lastName":"Lovelace"},
                {"creatorType":"editor","name":"Research Group"}
            ],
            "tags":[{"tag":"alpha","type":0},{"tag":"zeta","type":1}],
            "collections":[
                {"name":"Another Leaf","path":"External Root / Another Leaf"},
                {"name":"External Leaf","path":"External Root / External Leaf"}
            ]
        }),
        json!({
            "relations":{
                "dc:relation":["https://example.test/items/RELATED01","https://example.test/items/RELATED02"],
                "owl:sameAs":["https://example.test/items/SAME0001"]
            },
            "links":{
                "self":{"href":"https://api.zotero.org/users/0/items/PARENTAB","type":"application/json"},
                "alternate":{"href":"https://example.test/parent","type":"text/html"}
            }
        }),
    ])
}

fn expected_attachment_payload() -> Value {
    join_json_objects([
        json!({
            "key":"ATTACHAB",
            "itemType":"attachment",
            "parentItem":"PARENTAB",
            "linkMode":"imported_file",
            "title":"Attachment title",
            "contentType":"application/pdf",
            "filename":"Report.pdf",
            "charset":"UTF-8"
        }),
        json!({
            "version":11,
            "dateAdded":"2026-03-04T05:06:07Z",
            "dateModified":"2026-03-05T05:06:07Z",
            "tags":[{"tag":"scanned","type":0}]
        }),
        json!({
            "relations":{
                "dc:relation":["https://example.test/items/RELATED01","https://example.test/items/RELATED02"],
                "owl:sameAs":["https://example.test/items/SAME0001"]
            },
            "links":{
                "self":{"href":"https://api.zotero.org/users/0/items/ATTACHAB","type":"application/json"},
                "alternate":{"href":"https://example.test/attachment","type":"text/html"}
            }
        }),
    ])
}

fn mock_collection_path(server: &httpmock::MockServer, key: &str, name: &str, parent: Option<&str>) {
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&key.parse().expect("valid collection key"))
            .zotero_api_version(3);
        then.ok(&collection(key, name, parent)).into_inner();
    });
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

fn attachment(key: &str, parent_key: &str, content_type: &str) -> types::Item {
    let mut item = item(key, 2, "attachment", "PDF attachment");
    item.data.parent_item = Some(parent_key.into());
    item.data.content_type = Some(content_type.into());
    item.data.filename = Some("paper.pdf".into());
    item.data.md5 = Some("a1b2c3d4e5f60718293a4b5c6d7e8f90".into());
    item.data.link_mode = Some("imported_file".into());
    item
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
        ParentPayloadFields::default(),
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

#[test]
fn incomplete_collection_ancestor_chains_are_not_emitted_as_full_paths() {
    let cyclic = BTreeMap::from([
        (
            "COLL0001".to_owned(),
            CollectionNode {
                name: "One".into(),
                parent_key: Some("COLL0002".into()),
            },
        ),
        (
            "COLL0002".to_owned(),
            CollectionNode {
                name: "Two".into(),
                parent_key: Some("COLL0001".into()),
            },
        ),
    ]);
    assert!(membership_records(&["COLL0001".into()], &cyclic).is_empty());

    let missing_ancestor = BTreeMap::from([(
        "LEAF2345".to_owned(),
        CollectionNode {
            name: "Leaf".into(),
            parent_key: Some("RUTA2345".into()),
        },
    )]);
    assert!(membership_records(&["LEAF2345".into()], &missing_ancestor).is_empty());
}

#[tokio::test]
async fn failed_collection_ancestor_reads_never_return_partial_membership_payloads() {
    let server = httpmock::MockServer::start();
    let mut parent = raw_parent_item(&[]);
    parent["data"]["collections"] = json!(["LEAF2345"]);
    mock_raw_item_get(&server, "PARENTAB", &parent);
    mock_collection_path(&server, "LEAF2345", "Leaf", Some("RUTA2345"));
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/collections/RUTA2345");
        then.status(404).body("missing ancestor");
    });

    let service = local_service(&server);
    let result = service.resolve_parent_item(&ItemSelector::Key("PARENTAB".into())).await;
    assert!(result.is_err(), "a failed ancestor fetch must not become a partial membership path");
}

/// Builds a `format=versions` JSON body with `count` distinct canonical
/// 8-character keys (little-endian base-32 over the Zotero key alphabet,
/// which excludes `0`, `1`, and `O`).
fn versions_page_body(count: usize) -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHIJKLMNPQRSTUVWXYZ";
    let mut body = String::from("{");
    for i in 0..count {
        if i > 0 {
            body.push(',');
        }
        let mut n = i;
        let mut key = String::with_capacity(8);
        for _ in 0..8 {
            key.push(ALPHABET[n % ALPHABET.len()] as char);
            n /= ALPHABET.len();
        }
        body.push_str(&format!("\"{key}\": 6"));
    }
    body.push('}');
    body
}

// --- pure helpers ---

#[tokio::test]
async fn operational_trash_flags_are_positive_evidence_and_never_payload_fields() {
    let server = httpmock::MockServer::start_async().await;
    let service = local_service(&server);
    let library = LibraryIdentity::new(LibraryType::Users, 42);
    let parent = parent_with_selected_attachment(None);
    for flag in [json!(true), json!(1)] {
        let mut raw = raw_attachment_item();
        raw["data"]["deleted"] = flag;
        let item: types::Item = serde_json::from_value(raw).expect("typed read flag");
        assert!(confirmed_trashed(&item.data).expect("positive flag"));
        assert!(matches!(
            service.curate_attachment_metadata(library, &parent, &item, None),
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedTrashed
            })
        ));
        let changed = service.curate_changed_item(item, &mut BTreeMap::new()).await.expect("changed metadata");
        assert!(changed.confirmed_trashed);
        let payload = changed.attachment.expect("attachment").payload.to_payload();
        assert!(payload.get("deleted").is_none());
    }
    for flag in [Value::Null, json!(false), json!(0)] {
        let mut raw = raw_attachment_item();
        raw["data"]["deleted"] = flag;
        let item: types::Item = serde_json::from_value(raw).expect("optional read flag");
        assert!(!confirmed_trashed(&item.data).expect("no positive proof"));
    }
    let mut raw = raw_attachment_item();
    raw["data"]["deleted"] = json!(2);
    let item: types::Item = serde_json::from_value(raw).expect("integer is validated at source boundary");
    assert!(confirmed_trashed(&item.data).is_err());
    let mut raw = raw_parent_item(&[]);
    raw["data"]["deleted"] = json!(true);
    let item: types::Item = serde_json::from_value(raw).expect("parent read");
    assert!(matches!(
        service.curate_regular_parent(item, None, None).await,
        Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::ConfirmedTrashed
        })
    ));
}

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
    assert!(matches!(routed, ItemSelector::ExactTitle(_)));
}

#[test]
fn version_observations_report_stability_only_on_agreement() {
    let mut observations = crate::zotero::indexing_service::VersionObservations::default();
    assert!(observations.stable_candidate().is_none());
    observations.observe(Some(7));
    assert_eq!(observations.stable_candidate(), Some(7));
    assert!(!observations.is_unstable());
    observations.observe(Some(9));
    assert!(observations.is_unstable());
    assert!(observations.stable_candidate().is_none());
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

#[test]
fn source_outcomes_separate_retryability_from_removal_confirmation() {
    for outcome in [
        SourceOutcome::RetryablyUnavailable {
            reason: "unknown".to_owned(),
        },
        SourceOutcome::MissingBytes {
            reason: "missing".to_owned(),
        },
        SourceOutcome::NotConfigured,
    ] {
        assert!(outcome.is_retryable());
        assert!(!outcome.confirms_removal());
    }
    let generic = SourceOutcome::IncompatibleAttachment {
        reason: "metadata is insufficient".to_owned(),
    };
    assert!(!generic.is_retryable());
    assert!(!generic.confirms_removal());
    for outcome in [
        SourceOutcome::ConfirmedDeleted,
        SourceOutcome::ConfirmedTrashed,
        SourceOutcome::ConfirmedDetached,
        SourceOutcome::ConfirmedIncompatibleAttachment {
            reason: "positive current metadata".to_owned(),
        },
    ] {
        assert!(!outcome.is_retryable());
        assert!(outcome.confirms_removal());
    }
}

// --- SDK-backed reads over httpmock ---

#[tokio::test]
async fn title_resolution_pages_all_results_and_matches_exactly() {
    let server = httpmock::MockServer::start();
    let page_one = vec![item("AAAA2345", 1, "journalArticle", "Something Else")];
    let page_two = vec![item("BBBB2345", 2, "book", "Distributed")];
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

    let service = local_service(&server);
    let resolved = service
        .resolve_parent_item(&ItemSelector::ExactTitle(TitleSelector::normalize("distributed")))
        .await
        .expect("unique title match");
    assert_eq!(resolved.key, "BBBB2345");
    assert_eq!(resolved.payload.title.as_deref(), Some("Distributed"));
    assert_eq!(resolved.version, ObjectVersion(2));
}

#[tokio::test]
async fn raw_local_parent_and_changed_reads_keep_all_approved_fields_and_full_off_subtree_paths() {
    let server = httpmock::MockServer::start();
    let parent = raw_parent_item(&["LEAF2345", "LEAF2346"]);
    mock_raw_item_get(&server, "PARENTAB", &parent);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([parent]).to_string());
    });
    mock_collection_path(&server, "LEAF2345", "External Leaf", Some("RUTA2345"));
    mock_collection_path(&server, "LEAF2346", "Another Leaf", Some("RUTA2345"));
    mock_collection_path(&server, "RUTA2345", "External Root", None);

    let service = local_service(&server);
    let direct =
        service.resolve_parent_item(&ItemSelector::Key("PARENTAB".into())).await.expect("raw direct item is curated");
    let changed =
        service.fetch_changed_items(&["PARENTAB".into()]).await.expect("raw changed item is curated and enriched");
    let changed_parent = changed[0].payload.as_ref().expect("regular item payload");
    let direct_payload = crate::semantic::zotero_payload::parent_item_part(&direct).expect("final part");
    let direct_value = Value::Object(direct_payload.value);
    let expected = expected_parent_payload();
    assert_eq!(direct_value, changed_parent.to_payload());
    assert_eq!(direct_value, expected);
    assert_eq!(changed_parent.collections.len(), 2, "memberships outside any selector are enriched");
    for forbidden in ["accessDate", "citationKey", "unknownExtra", "md5", "mtime", "LEAF2345"] {
        assert!(!direct_value.to_string().contains(forbidden), "unapproved value {forbidden} must not leak");
    }
    assert!(direct_value["links"].get("up").is_none(), "unsupported link relations must not leak");
}

#[tokio::test]
async fn raw_web_direct_and_changed_reads_keep_complete_attachment_projection() {
    let server = httpmock::MockServer::start();
    let parent_body = raw_parent_item(&["LEAF2345", "LEAF2346"]);
    let attachment_body = raw_attachment_item();
    mock_raw_item_get(&server, "PARENTAB", &parent_body);
    mock_collection_path(&server, "LEAF2345", "External Leaf", Some("RUTA2345"));
    mock_collection_path(&server, "LEAF2346", "Another Leaf", Some("RUTA2345"));
    mock_collection_path(&server, "RUTA2345", "External Root", None);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([attachment_body.clone()]).to_string());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([parent_body]).to_string());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "ATTACHAB");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([attachment_body.clone()]).to_string());
    });

    let service = remote_service(&server);
    let direct_parent =
        service.resolve_parent_item(&ItemSelector::Key("PARENTAB".into())).await.expect("raw web parent is curated");
    let changed_parent =
        service.fetch_changed_items(&["PARENTAB".into()]).await.expect("raw web changed parent is curated");
    let direct_parent_payload =
        Value::Object(crate::semantic::zotero_payload::parent_item_part(&direct_parent).expect("parent part").value);
    let changed_parent_payload = changed_parent[0].payload.as_ref().expect("changed parent payload").to_payload();
    let expected_parent = expected_parent_payload();
    assert_eq!(direct_parent_payload, expected_parent);
    assert_eq!(changed_parent_payload, expected_parent);
    assert_eq!(direct_parent.payload.collections.len(), 2);
    assert_eq!(changed_parent[0].payload.as_ref().expect("changed parent payload").collections.len(), 2);

    let target = service
        .resolve_indexing_attachment(LibraryIdentity::new(LibraryType::Users, 0), &direct_parent)
        .await
        .expect("raw web child is selected and curated");
    assert!(matches!(target.source, AttachmentSource::WebBinary { .. }));
    assert_eq!(target.parent_key, "PARENTAB");
    assert_eq!(target.freshness.filename, "Report.pdf");
    assert_eq!(target.freshness.md5_hex.as_deref(), Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(target.freshness.mtime_ms, Some(123456));
    let changed_attachment =
        service.fetch_changed_items(&["ATTACHAB".into()]).await.expect("raw web changed attachment is curated");
    let changed_payload = &changed_attachment[0].attachment.as_ref().expect("changed attachment projection").payload;
    let changed_metadata = changed_attachment[0].attachment.as_ref().expect("changed attachment metadata");
    assert_eq!(changed_metadata.md5.as_deref(), Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(changed_metadata.mtime_ms.as_deref(), Some("123456"));
    let target_payload = target.payload.to_payload();
    assert_eq!(target_payload, changed_payload.to_payload());
    assert_eq!(target_payload, expected_attachment_payload());
    for forbidden in ["md5", "mtime", "accessDate", "enclosure"] {
        assert!(!target_payload.to_string().contains(forbidden), "unapproved value {forbidden} must not leak");
    }
}

#[tokio::test]
async fn raw_local_attachment_projection_reaches_target_and_changed_payload() {
    let server = httpmock::MockServer::start();
    let parent_body = raw_parent_item(&[]);
    let attachment_body = raw_attachment_item();
    mock_raw_item_get(&server, "PARENTAB", &parent_body);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([attachment_body.clone()]).to_string());
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "ATTACHAB");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "11")
            .header("Content-Type", "application/json")
            .body(json!([attachment_body]).to_string());
    });

    let existing = tempfile::NamedTempFile::new().expect("test-owned local file");
    let existing_path = existing.path().to_owned();
    let location = url::Url::from_file_path(&existing_path).expect("file URL").to_string();
    server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/ATTACHAB/file");
        then.status(302).header("Location", location.clone());
    });

    let service = local_service(&server);
    let parent =
        service.resolve_parent_item(&ItemSelector::Key("PARENTAB".into())).await.expect("raw local parent is curated");
    let target = service
        .resolve_indexing_attachment(LibraryIdentity::new(LibraryType::Users, 0), &parent)
        .await
        .expect("raw local child is selected and curated");
    let AttachmentSource::LocalStored {
        path,
    } = &target.source
    else {
        panic!("local file redirect should produce a local stored source");
    };
    assert_eq!(path, &existing_path);

    let changed =
        service.fetch_changed_items(&["ATTACHAB".into()]).await.expect("raw local changed attachment is curated");
    let changed_metadata = changed[0].attachment.as_ref().expect("changed attachment projection");
    assert_eq!(changed_metadata.payload.to_payload(), expected_attachment_payload());
    assert_eq!(target.payload.to_payload(), expected_attachment_payload());
    assert_eq!(target.payload.to_payload(), changed_metadata.payload.to_payload());
    assert_eq!(target.freshness.md5_hex.as_deref(), Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(target.freshness.mtime_ms, Some(123456));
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
        } else if resolution.key == "HTML0001" {
            assert!(matches!(
                &resolution.result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::ConfirmedIncompatibleAttachment { .. }
                })
            ));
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
        assert!(outcome.is_retryable());
        assert!(!outcome.confirms_removal());
    }
    assert!(outcome_for(&resolutions, "DETACH01").confirms_removal());
    assert!(matches!(outcome_for(&resolutions, "DETACH01"), SourceOutcome::ConfirmedDetached));
    for key in ["NOMIME01", "BADMIME1"] {
        let outcome = outcome_for(&resolutions, key);
        assert!(matches!(outcome, SourceOutcome::IncompatibleAttachment { .. }), "{key}: {outcome:?}");
        assert!(!outcome.confirms_removal());
    }
    for key in ["TEXTPLN1", "NONTYPE1", "TRASHED1"] {
        assert!(outcome_for(&resolutions, key).confirms_removal(), "{key} has positive current evidence");
    }
    assert!(matches!(outcome_for(&resolutions, "TEXTPLN1"), SourceOutcome::ConfirmedIncompatibleAttachment { .. }));
    assert!(matches!(outcome_for(&resolutions, "NONTYPE1"), SourceOutcome::ConfirmedIncompatibleAttachment { .. }));
    assert!(matches!(outcome_for(&resolutions, "TRASHED1"), SourceOutcome::ConfirmedTrashed));
    assert!(matches!(
        &resolutions.iter().find(|item| item.key == "BADVER01").expect("envelope row").result,
        Err(IndexingSourceError::Decode(_))
    ));
    for key in ["NPRN2345", "BADPAR23"] {
        let result = service.resolve_parent_item(&ItemSelector::Key(key.to_owned())).await;
        assert!(
            matches!(
                &result,
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::RetryablyUnavailable { .. }
                })
            ),
            "{key}: {result:?}"
        );
    }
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
async fn legacy_byte_resolver_keeps_missing_parent_metadata_retryable() {
    let server = httpmock::MockServer::start();
    let sibling = raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file");
    let mut pinned = raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_file");
    pinned["data"]["parentItem"] = Value::Null;
    let children = json!([sibling, pinned]);
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items/PARENTAB/children")
            .query_param("itemType", "attachment")
            .query_param("start", "0");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
    });
    let file_probe = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/PDF00001/file");
        then.status(404);
    });

    let service = local_service(&server);
    let error = service
        .resolve_indexing_attachment(
            LibraryIdentity::new(LibraryType::Users, 0),
            &parent_with_selected_attachment(Some("PDF00002")),
        )
        .await
        .expect_err("legacy byte resolution must honor the pin's unknown metadata");
    assert!(matches!(
        error,
        IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable { .. }
        }
    ));
    file_probe.assert_calls(0);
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
            outcome: SourceOutcome::ConfirmedDetached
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
    let stored_url = url::Url::from_file_path(stored.path()).expect("file url").to_string();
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
        let result = local.resolve_attachment_bytes(library, metadata).await;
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
        let result = remote.resolve_attachment_bytes(library, metadata).await;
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

    let service = local_service(&server);
    let error = service
        .resolve_parent_item(&ItemSelector::ExactTitle(TitleSelector::normalize("twins")))
        .await
        .expect_err("ambiguity must fail");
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
    assert_eq!(parents[0].payload.title.as_deref(), Some("First parent"));
    assert_eq!(parents[1].payload.title.as_deref(), Some("Second parent"));
}

#[tokio::test]
async fn collection_traversal_reaches_descendants_and_deduplicates() {
    let server = httpmock::MockServer::start();
    // root R1 -> child R2 -> child R3, and R3 links back to R1 (cycle)
    let root = collection("STEM2345", "Root Collection", None);
    let child = collection("CHLD2345", "Child Collection", Some("STEM2345"));
    let grandchild = collection("GRND2345", "Grandchild", Some("CHLD2345"));
    server.list_subcollections(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"STEM2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&vec![child]).into_inner();
    });
    server.list_subcollections(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CHLD2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&vec![grandchild]).into_inner();
    });
    server.list_subcollections(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"GRND2345".parse().expect("valid key"))
            .zotero_api_version(3);
        // cycle: grandchild lists root as its child again
        let cycle = collection("STEM2345", "Root Collection", Some("GRND2345"));
        then.ok(&vec![cycle]).into_inner();
    });
    // items only under the grandchild
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"GRND2345".parse().expect("valid key"))
            .zotero_api_version(3);
        let items = vec![{
            let mut parent = item("DCMT2345", 4, "journalArticle", "Deep Item");
            parent.data.collections = vec!["GRND2345".into()];
            parent
        }];
        then.ok(&items).into_inner().header("Total-Results", "1");
    });
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"STEM2345".parse().expect("valid key"))
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header("Total-Results", "0");
    });
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CHLD2345".parse().expect("valid key"))
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header("Total-Results", "0");
    });
    // item + member-collection fetches
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"DCMT2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&{
            let mut parent = item("DCMT2345", 4, "journalArticle", "Deep Item");
            parent.data.collections = vec!["GRND2345".into()];
            parent
        })
        .into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"GRND2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection("GRND2345", "Grandchild", Some("CHLD2345"))).into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CHLD2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection("CHLD2345", "Child Collection", Some("STEM2345"))).into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"STEM2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&root).into_inner();
    });

    let service = local_service(&server);
    let resolved = service
        .resolve_collection_parents(&["STEM2345".to_owned()])
        .await
        .expect("traversal succeeds through the cycle");
    assert_eq!(resolved.len(), 1, "the descendant item resolves exactly once");
    assert_eq!(resolved[0].key, "DCMT2345");
    let collections = &resolved[0].payload.collections;
    assert_eq!(collections.len(), 1);
    assert_eq!(
        collections[0].path, "Root Collection / Child Collection / Grandchild",
        "membership path spans the full ancestor chain"
    );
}

#[tokio::test]
async fn subcollection_listing_paginates_before_traversal() {
    let server = httpmock::MockServer::start();
    // The first child page fills the traversal limit exactly; the deep
    // item hangs under a child that arrives only on the SECOND page, so
    // reaching it proves ordinary pagination ran before traversal.
    let page1: Vec<types::Collection> = (0..u64::from(PAGE_LIMIT))
        .map(|i| collection(&canonical_test_key(i as usize + 1), &format!("Child {i}"), Some("TRUNK234")))
        .collect();
    let deep_child_key = canonical_test_key(u64::from(PAGE_LIMIT) as usize + 1);
    let page2 = vec![collection(&deep_child_key, "Deep Child", Some("TRUNK234"))];
    let page1_mock = server.list_subcollections(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"TRUNK234".parse().expect("valid key"))
            .start(0)
            .zotero_api_version(3);
        then.ok(&page1).into_inner();
    });
    let page2_mock = server.list_subcollections(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"TRUNK234".parse().expect("valid key"))
            .start(u64::from(PAGE_LIMIT))
            .zotero_api_version(3);
        then.ok(&page2).into_inner();
    });
    let mut deep_item = item("DEEP2234", 5, "journalArticle", "Deep Item");
    deep_item.data.collections = vec![deep_child_key.clone()];
    let deep_item = deep_item;
    // Definition order matters: the first matching mock serves, so the
    // deep child's items mock precedes the empty catch-all below.
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&deep_child_key.parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&vec![deep_item.clone()]).into_inner().header("Total-Results", "1");
    });
    // Deep child collections have no children of their own; a catch-all
    // mock covers the per-child subcollection lookups after the ordered
    // TRUNK pages above.
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path_matches(regex::Regex::new("^/[^/]+/[^/]+/collections/[A-Z2-9]{8}/collections$").expect("regex"));
        then.status(200).json_body(serde_json::json!([]));
    });
    // Every reached collection contributes its directly associated items;
    // only the deep child holds one.
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path_matches(regex::Regex::new("^/users/0/collections/[A-Z2-9]{8}/items$").expect("regex"));
        then.status(200).json_body(serde_json::json!([])).header("Total-Results", "0");
    });
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"DEEP2234".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&deep_item).into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&deep_child_key.parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection(&deep_child_key, "Deep Child", Some("TRUNK234"))).into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"TRUNK234".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection("TRUNK234", "Root Collection", None)).into_inner();
    });

    let service = local_service(&server);
    let resolved = service
        .resolve_collection_parents(&["TRUNK234".to_owned()])
        .await
        .expect("traversal resolves across both subcollection pages");
    page1_mock.assert();
    page2_mock.assert();
    assert_eq!(resolved.len(), 1, "the deep item resolves exactly once");
    assert_eq!(resolved[0].key, "DEEP2234");
    let collections = &resolved[0].payload.collections;
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].path, "Root Collection / Deep Child");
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
async fn reconciliation_reads_versions_deleted_and_captures_stability() {
    let server = httpmock::MockServer::start();
    // item versions map (one page, short)
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1")
            .body(r#"{"DCMT2345": 6, "ITEM0002": 7}"#);
    });
    // collection versions map (one page, short)
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("since", "5")
            .query_param("format", "versions");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1")
            .body(r#"{"CLCT2345": 8}"#);
    });
    // deleted: typed generated op
    server.get_deleted(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
        let deleted = types::DeletedResponse {
            collections: vec!["GONE0001".into()],
            items: vec!["GONE2345".into()],
            searches: Vec::new(),
            tags: Vec::new(),
        };
        then.ok(&deleted)
            .into_inner()
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1");
    });

    let service = local_service(&server);
    let observations = service.read_reconciliation(5).await.expect("reconciliation reads succeed");
    assert_eq!(observations.changed_item_versions.len(), 2);
    assert_eq!(observations.changed_collection_versions.len(), 1);
    assert_eq!(observations.deleted.items, vec!["GONE2345".to_owned()]);
    assert_eq!(observations.deleted.collections, vec!["GONE0001".to_owned()]);
    assert!(!observations.versions.is_unstable(), "all three responses agree on version 9");
    assert_eq!(observations.versions.stable_candidate(), Some(9));
    assert_eq!(observations.server_id, Some(ServerId("local-server-1".to_owned())));
    assert!(observations.server_id_stable, "every response reports the same present server identity");
    assert_eq!(observations.stable_candidate(), Some(9), "the combined cursor gate accepts a fully stable pass");
}

#[tokio::test]
async fn local_file_probe_classifies_redirects_and_missing_files() {
    let server = httpmock::MockServer::start();
    // A REAL existing local file: the probe validates existence outside
    // the async worker before returning a local-stored source.
    let existing = tempfile::NamedTempFile::new().expect("temp file");
    let existing_path = existing.path().to_owned();
    let file_url = url::Url::from_file_path(&existing_path).expect("file url").as_str().to_owned();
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
    let file_url = url::Url::from_file_path(unreadable.path()).expect("file url").as_str().to_owned();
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
async fn attachment_target_resolution_verifies_parent_item_and_pdf_type() {
    let server = httpmock::MockServer::start();
    let parent = item("PARENTAB", 3, "journalArticle", "A paper");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&parent).into_inner();
    });
    let children = vec![
        attachment("BADPDF23", "PARENTAB", "text/html"),
        attachment("WRNG2345", "PARENTXY", "application/pdf"),
        attachment("TARGET34", "PARENTAB", "application/pdf"),
    ];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .item_type("attachment")
            .zotero_api_version(3);
        then.ok(&children).into_inner();
    });
    let stored = tempfile::NamedTempFile::new().expect("temp file");
    let stored_path = stored.path().to_owned();
    let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
    server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
        then.status(302).header("Location", stored_url.clone());
    });

    let service = local_service(&server);
    let resolved_parent =
        service.resolve_parent_item(&ItemSelector::Key("PARENTAB".to_owned())).await.expect("parent resolves");
    let library =
        crate::zotero::indexing_source::LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 0);
    let target = service
        .resolve_indexing_attachment(library, &resolved_parent)
        .await
        .expect("one compatible PDF attachment resolves");
    assert_eq!(target.key, "TARGET34");
    assert_eq!(target.parent_key, "PARENTAB");
    assert!(target.media.is_pdf_extraction_target());
    assert_eq!(target.source.kind(), "local-stored", "the local redirect resolves to a local-stored source");
}

#[tokio::test]
async fn attachment_first_resolution_pins_the_selected_child() {
    let server = httpmock::MockServer::start();
    let parent = item("PARENTAB", 3, "journalArticle", "A paper");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&parent).into_inner();
    });
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"TARGET34".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&attachment("TARGET34", "PARENTAB", "application/pdf")).into_inner();
    });
    // Two compatible PDF attachments: ordinary key-sorted selection would
    // be ambiguous, so without the attachment-first marker this run could
    // not resolve at all.
    let children = vec![
        attachment("TARGET34", "PARENTAB", "application/pdf"),
        attachment("AAAAPDF3", "PARENTAB", "application/pdf"),
    ];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .item_type("attachment")
            .zotero_api_version(3);
        then.ok(&children).into_inner();
    });
    let stored = tempfile::NamedTempFile::new().expect("temp file");
    let stored_path = stored.path().to_owned();
    let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
    server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
        then.status(302).header("Location", stored_url.clone());
    });

    let service = local_service(&server);
    // The parent is entered through an attachment whose `parentItem`
    // names it: the resolver must remember exactly that child.
    let resolved_parent = service
        .resolve_parent_item(&ItemSelector::Key("TARGET34".to_owned()))
        .await
        .expect("the attachment resolves through its parent");
    assert_eq!(resolved_parent.selected_attachment_key.as_deref(), Some("TARGET34"));

    let library = LibraryIdentity::new(LibraryType::Users, 0);
    let target = service
        .resolve_indexing_attachment(library, &resolved_parent)
        .await
        .expect("the pinned attachment resolves without ambiguity");
    assert_eq!(target.key, "TARGET34", "the attachment-first child is pinned");
}

#[tokio::test]
async fn attachment_first_selected_known_non_pdf_child_is_confirmed_incompatible() {
    let server = httpmock::MockServer::start();
    let parent = item("PARENTAB", 3, "journalArticle", "A paper");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&parent).into_inner();
    });
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"DECAY234".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&attachment("DECAY234", "PARENTAB", "text/html")).into_inner();
    });
    let children =
        vec![attachment("TARGET34", "PARENTAB", "application/pdf"), attachment("DECAY234", "PARENTAB", "text/html")];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .item_type("attachment")
            .zotero_api_version(3);
        then.ok(&children).into_inner();
    });

    let service = local_service(&server);
    let resolved_parent = service
        .resolve_parent_item(&ItemSelector::Key("DECAY234".to_owned()))
        .await
        .expect("an incompatible attachment still resolves its parent");
    let library = LibraryIdentity::new(LibraryType::Users, 0);
    let error = service
        .resolve_indexing_attachment(library, &resolved_parent)
        .await
        .expect_err("the pinned child no longer satisfies the compatibility contract");
    match error {
        IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::ConfirmedIncompatibleAttachment {
                reason,
            },
        } => assert!(reason.contains("DECAY234"), "the reason names the pin: {reason}"),
        other => panic!("expected a positive known non-PDF outcome, got {other:?}"),
    }
}

#[tokio::test]
async fn attachment_first_selected_absent_child_does_not_fall_back_to_sibling() {
    let server = httpmock::MockServer::start();
    let parent = item("PARENTAB", 3, "journalArticle", "A paper");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&parent).into_inner();
    });
    // The pin resolves through its parent, but the fresh child list does
    // not contain it. Its 404/departure cannot select a sibling.
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"ZZZZZZZZ".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&attachment("ZZZZZZZZ", "PARENTAB", "application/pdf")).into_inner();
    });
    let children = vec![attachment("TARGET34", "PARENTAB", "application/pdf")];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .item_type("attachment")
            .zotero_api_version(3);
        then.ok(&children).into_inner();
    });
    let stored = tempfile::NamedTempFile::new().expect("temp file");
    let stored_path = stored.path().to_owned();
    let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
    let sibling_file = server.mock(move |when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
        then.status(302).header("Location", stored_url.clone());
    });

    let service = local_service(&server);
    let resolved_parent = service
        .resolve_parent_item(&ItemSelector::Key("ZZZZZZZZ".to_owned()))
        .await
        .expect("the parent resolves even from a vanished attachment key");
    assert_eq!(resolved_parent.selected_attachment_key.as_deref(), Some("ZZZZZZZZ"));

    let library = LibraryIdentity::new(LibraryType::Users, 0);
    let error = service
        .resolve_indexing_attachment(library, &resolved_parent)
        .await
        .expect_err("a vanished pin remains an explicit target outcome");
    match error {
        IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable {
                reason,
            },
        } => assert!(reason.contains("ZZZZZZZZ"), "the outcome names the pinned key: {reason}"),
        other => panic!("expected a retryable pinned-key outcome, got {other:?}"),
    }
    sibling_file.assert_calls(0);
}

#[tokio::test]
async fn reconciliation_is_unstable_when_headers_are_missing_or_mixed() {
    let server = httpmock::MockServer::start();
    // item versions: page one fills PAGE_LIMIT (100) so the loop pages
    // on; page two omits Last-Modified-Version entirely.
    let page_one = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1")
            .query_param("start", "0");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1")
            .body(versions_page_body(100));
    });
    let page_two = server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1")
            .query_param("start", "100");
        then.status(200).body(r#"{}"#);
    });
    // collections + deleted report version 9 with the same server ID so
    // ONLY the second item page causes the instability.
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("since", "5")
            .query_param("format", "versions");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1")
            .body(r#"{}"#);
    });
    server.get_deleted(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
        let deleted = types::DeletedResponse::default();
        then.ok(&deleted)
            .into_inner()
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1");
    });

    let service = local_service(&server);
    let observations = service.read_reconciliation(5).await.expect("reads succeed");
    page_one.assert();
    page_two.assert();
    assert_eq!(observations.changed_item_versions.len(), 100, "both item pages are consumed");
    assert!(observations.versions.is_unstable(), "a page without Last-Modified-Version must mark the pass unstable");
    assert!(observations.versions.stable_candidate().is_none());
    assert!(observations.stable_candidate().is_none(), "the combined cursor gate must refuse an unstable pass");
}

#[tokio::test]
async fn reconciliation_is_unstable_when_the_only_page_omits_the_version_header() {
    let server = httpmock::MockServer::start();
    // One short item page without Last-Modified-Version: stability never
    // depends on paging depth.
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1");
        then.status(200).body(r#"{"ITEM2345": 6}"#);
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("since", "5")
            .query_param("format", "versions");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{}"#);
    });
    server.get_deleted(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
        then.ok(&types::DeletedResponse::default()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
    });

    let service = local_service(&server);
    let observations = service.read_reconciliation(5).await.expect("reads succeed");
    assert!(observations.versions.is_unstable());
    assert!(observations.stable_candidate().is_none());
}

#[tokio::test]
async fn reconciliation_marks_mixed_server_ids_unstable_for_the_local_partition() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1")
            .body(r#"{"ITEM2345": 6}"#);
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("since", "5")
            .query_param("format", "versions");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-2")
            .body(r#"{}"#);
    });
    server.get_deleted(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
        then.ok(&types::DeletedResponse::default())
            .into_inner()
            .header(LAST_MODIFIED_VERSION_HEADER, "9")
            .header("Zotero-Server-ID", "local-server-1");
    });

    let service = local_service(&server);
    let observations = service.read_reconciliation(5).await.expect("reads succeed");
    assert!(!observations.versions.is_unstable(), "versions agree on 9");
    assert!(!observations.server_id_stable, "differing server identities mark the local partition unstable");
    assert!(observations.stable_candidate().is_none(), "the combined gate refuses a partition identity change");
}

#[tokio::test]
async fn reconciliation_marks_a_local_pass_without_server_ids_unusable() {
    let server = httpmock::MockServer::start();
    // No response carries Zotero-Server-ID: a local cursor SHALL include
    // the server ID, so this pass must not yield a usable candidate.
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("since", "5")
            .query_param("format", "versions")
            .query_param("includeTrashed", "1");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{"ITEM2345": 6}"#);
    });
    server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/collections")
            .query_param("since", "5")
            .query_param("format", "versions");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{}"#);
    });
    server.get_deleted(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
        then.ok(&types::DeletedResponse::default()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
    });

    let service = local_service(&server);
    let observations = service.read_reconciliation(5).await.expect("reads succeed");
    assert_eq!(observations.versions.stable_candidate(), Some(9));
    assert!(observations.server_id.is_none());
    assert!(!observations.server_id_stable, "an all-absent local server identity is not a usable partition");
    assert!(observations.stable_candidate().is_none());
}

#[test]
fn version_observations_require_all_present_and_equal() {
    let mut versions = super::VersionObservations::default();
    assert_eq!(versions.stable_candidate(), None, "no observations, no candidate");
    assert!(!versions.is_unstable(), "an empty pass is not unstable");

    versions.observe(Some(7));
    versions.observe(Some(7));
    assert_eq!(versions.stable_candidate(), Some(7));
    assert!(!versions.is_unstable());

    versions.observe(None);
    assert_eq!(versions.stable_candidate(), None, "a missing observation is instability");
    assert!(versions.is_unstable());

    let mut disagree = super::VersionObservations::default();
    disagree.observe(Some(7));
    disagree.observe(Some(8));
    assert_eq!(disagree.stable_candidate(), None);
    assert!(disagree.is_unstable());
}

#[tokio::test]
async fn ancestor_cycles_terminate_and_omit_incomplete_memberships() {
    let server = httpmock::MockServer::start();
    // A <-> B malformed parent cycle: the item's member collection A
    // resolves, but the root-to-leaf path stays partial.
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CYCLAA23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection("CYCLAA23", "Cycle A", Some("CYCLBB23"))).into_inner();
    });
    server.get_collection(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CYCLBB23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection("CYCLBB23", "Cycle B", Some("CYCLAA23"))).into_inner();
    });
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"CYCLIT23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&{
            let mut parent = item("CYCLIT23", 2, "journalArticle", "Cycled Item");
            parent.data.collections = vec!["CYCLAA23".into()];
            parent
        })
        .into_inner();
    });

    let service = local_service(&server);
    let resolved = service
        .resolve_parent_item(&ItemSelector::Key("CYCLIT23".to_owned()))
        .await
        .expect("resolution terminates despite the ancestor cycle");
    let collections = &resolved.payload.collections;
    assert!(collections.is_empty(), "a cycle cannot be presented as a complete membership path");
}

#[tokio::test]
async fn changed_item_projection_uses_generated_curated_records() {
    let server = httpmock::MockServer::start();
    let service = local_service(&server);
    let mut nodes = BTreeMap::new();
    let regular = item("CURN2345", 11, "journalArticle", "Curated");
    let changed = service.curate_changed_item(regular, &mut nodes).await.expect("regular item projection");
    assert_eq!(changed.key, "CURN2345");
    assert_eq!(changed.item_type, "journalArticle");
    assert!(changed.payload.is_some());
    assert!(changed.attachment.is_none());
    assert_eq!(changed.payload.as_ref().and_then(|payload| payload.title.as_deref()), Some("Curated"));

    let changed_attachment = service
        .curate_changed_item(attachment("ATCH2345", "PRNT2345", "application/pdf"), &mut nodes)
        .await
        .expect("attachment projection");
    assert!(changed_attachment.payload.is_none());
    let metadata = changed_attachment.attachment.expect("attachment metadata");
    assert_eq!(metadata.payload.content_type.as_deref(), Some("application/pdf"));
    assert_eq!(metadata.payload.link_mode.as_deref(), Some("imported_file"));
}

#[tokio::test]
async fn batched_item_fetch_groups_keys_by_fifty() {
    let server = httpmock::MockServer::start();
    let batch_mock = server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param_exists("itemKey");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").body("[]");
    });

    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRST";
    let keys: Vec<String> = (0..60)
        .map(|index| {
            let first = ALPHABET[index / ALPHABET.len()];
            let second = ALPHABET[index % ALPHABET.len()];
            format!("KY{}{}2345", first as char, second as char)
        })
        .collect();
    let service = local_service(&server);
    let _ = service.fetch_changed_items(&keys).await.expect("batched fetch succeeds");
    assert_eq!(batch_mock.calls(), 2, "60 keys split into 50+10 batches");
}
