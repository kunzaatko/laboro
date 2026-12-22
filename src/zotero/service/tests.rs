use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::zotero::client::{
    Client, ClientPolicy, RetryPolicy, Source, no_throttle_no_backoff_policies, remote_policy,
};
use crate::zotero::contracts::WriteOutcomeStatus;
use crate::zotero::contracts::{ItemOperation, WriteOptions};
use crate::zotero::driver::{LocalClient, RemoteClient, SelectedReadService, TransportEnablement, ZoteroDriver};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::{config::ZoteroConfig, transport::LAST_MODIFIED_VERSION_HEADER};
use httpmock::Method::{DELETE, GET, PATCH, POST};
use tokio::sync::Barrier;

use super::{SearchParams, ZoteroService};

mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
use generated::MockServerExt;

fn config_at(url: &str, api_key: Option<&str>) -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: url.parse().expect("valid base URL"),
        web_base_url: url.parse().expect("valid base URL"),
        api_key: api_key.map(str::to_owned),
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
    }
}

fn item_data(item_type: &str, title: &str) -> types::ItemData {
    types::ItemData {
        item_type: item_type.into(),
        title: Some(title.into()),
        ..Default::default()
    }
}

fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
    crate::zotero::test_fixtures::item(key, version, item_type, title)
}

fn remote_service_for_test(server: &httpmock::MockServer, api_key: &str) -> ZoteroService<RemoteClient> {
    let client = Client::new(Source::Remote, &server.base_url(), &no_throttle_no_backoff_policies().remote);
    ZoteroService::new(
        RemoteClient::from_shared_client_for_tests(client),
        &config_at(&server.base_url(), Some(api_key)),
        0,
    )
}

fn mock_local_health(server: &httpmock::MockServer) {
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
    });
}

fn mock_remote_auth(server: &httpmock::MockServer, api_key: &str) {
    server.get_current_key(|when, then| {
        when.zotero_api_key(api_key).zotero_api_version(3);
        let key_info = types::KeyInfo {
            access: None,
            key: Some(api_key.to_owned()),
            user_id: 0,
            username: "test-user".to_owned(),
        };
        then.ok(&key_info);
    });
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
    });
}

fn fast_remote_policy_for_tests() -> ClientPolicy {
    let mut policy = remote_policy();
    policy.retry = RetryPolicy {
        total_attempts: NonZeroU32::new(3).expect("3 is non-zero"),
        base_delay: Duration::from_millis(20),
        multiplier: 2,
        cap: Duration::from_millis(80),
    };
    // Shared-client tests exercise concurrency/retry/pause behavior without the
    // default 1 req/s pacing quota.
    policy.general_quota = None;
    policy
}

fn one_attempt_remote_policy_for_tests() -> ClientPolicy {
    let mut policy = remote_policy();
    policy.retry = RetryPolicy {
        total_attempts: NonZeroU32::new(1).expect("1 is non-zero"),
        base_delay: Duration::from_millis(20),
        multiplier: 2,
        cap: Duration::from_millis(80),
    };
    policy.general_quota = None;
    policy
}

/// Builds two typed service wrappers over ONE shared remote-policy client.
///
/// These tests assert shared gateway state (retry/pause/quota) across callers,
/// not local-vs-remote transport isolation.
fn shared_services_over_shared_remote_client_with_policy(
    server: &httpmock::MockServer,
    api_key: &str,
    policy: &ClientPolicy,
) -> (ZoteroService<LocalClient>, ZoteroService<RemoteClient>) {
    let shared_client = Client::new(Source::Remote, &server.base_url(), policy);
    let cfg = config_at(&server.base_url(), Some(api_key));
    let local = ZoteroService::new(LocalClient::from_shared_client_for_tests(shared_client.clone()), &cfg, 0);
    let remote = ZoteroService::new(RemoteClient::from_shared_client_for_tests(shared_client), &cfg, 0);
    (local, remote)
}

#[tokio::test]
async fn read_methods_route_through_gateway_and_return_expected_shapes() {
    let server = httpmock::MockServer::start();
    mock_local_health(&server);

    let get_item_response = item("JTEMAB23", 10, "book", "Gateway Item");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JTEMAB23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&get_item_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "10");
    });

    let search_response = vec![item("SRCHAB23", 11, "book", "Search Hit")];
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .q("gateway")
            .limit(NonZeroU64::new(10).expect("10 is non-zero"))
            .start(0)
            .zotero_api_version(3);
        then.ok(&search_response.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11");
    });

    let children_response = vec![item("CHLDAB23", 12, "note", "Child")];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JTEMAB23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&children_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12");
    });

    let collection_items_response = vec![item("COLLAB23", 13, "book", "Collection Item")];
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"CLKKEY23".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection_items_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13");
    });

    let tags_response: Vec<types::Tag> = Vec::new();
    server.list_tags(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
        then.ok(&tags_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "14");
    });

    let fulltext_response = types::FulltextContent {
        content: "Fulltext content".to_owned(),
        indexed_chars: Some(16),
        total_chars: Some(16),
        indexed_pages: None,
        total_pages: None,
    };
    server.get_item_fulltext(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JTEMAB23".parse().expect("valid key"))
            .zotero_api_key("")
            .zotero_api_version(3);
        then.ok(&fulltext_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "15");
    });

    let driver = ZoteroDriver::new(
        &config_at(&server.base_url(), None),
        TransportEnablement {
            local: true,
            remote: false,
        },
    )
    .await
    .expect("driver should construct");

    let service = match driver.read_service().expect("local read service should be available") {
        SelectedReadService::Local(service) => service.clone(),
        SelectedReadService::Remote(_) => panic!("expected local read backend"),
    };

    let got_item = service.get_item("JTEMAB23").await.expect("get_item should succeed");
    assert_eq!(got_item.data.key, "JTEMAB23");
    assert_eq!(got_item.library_version, Some(10));

    let search_params = SearchParams {
        query: "gateway",
        qmode: None,
        collection_key: None,
        tags_all: &[],
        tags_any: &[],
        item_types: &[],
        include_trashed: false,
        sort_field: None,
        sort_direction: None,
        limit: Some(10),
        offset: 0,
    };
    let search = service.search_items_advanced(&search_params).await.expect("search_items_advanced should succeed");
    assert_eq!(search.data.len(), 1);
    assert_eq!(search.data[0].key, "SRCHAB23");

    let children =
        service.get_item_children_filtered("JTEMAB23", None).await.expect("get_item_children should succeed");
    assert_eq!(children.data.len(), 1);
    assert_eq!(children.data[0].key, "CHLDAB23");

    let collection_items = service.get_collection_items("CLKKEY23").await.expect("get_collection_items should succeed");
    assert_eq!(collection_items.data.len(), 1);
    assert_eq!(collection_items.data[0].key, "COLLAB23");

    let tags = service.list_tags().await.expect("list_tags should succeed");
    assert!(tags.data.is_empty());

    let fulltext = service.get_item_fulltext("JTEMAB23").await.expect("get_item_fulltext should succeed");
    assert_eq!(fulltext.data.content, "Fulltext content");
}

#[tokio::test]
async fn write_methods_and_batch_execution_use_gateway() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();
    mock_remote_auth(&server, api_key);

    let patch = types::ItemPatch {
        title: Some("Updated via gateway".to_owned()),
        ..Default::default()
    };
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PATCHAB2".parse().expect("valid key"))
            .if_unmodified_since_version(3)
            .zotero_api_key(api_key)
            .zotero_api_version(3)
            .body(&patch);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
    });

    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"DELETAB2".parse().expect("valid key"))
            .if_unmodified_since_version(7)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "8");
    });

    let mut create_resp = types::MultiWriteResponse::default();
    create_resp.success.insert("0".to_owned(), "NOTE0001".to_owned());
    server.create_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key(api_key).zotero_api_version(3);
        then.ok(&create_resp).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
    });

    let driver = ZoteroDriver::new(
        &config_at(&server.base_url(), Some(api_key)),
        TransportEnablement {
            local: false,
            remote: true,
        },
    )
    .await
    .expect("driver should construct");
    let service = driver.write_service().await.expect("remote write service should be available");

    let patched = service.patch_item("PATCHAB2", 3, patch.clone()).await.expect("patch_item should succeed");
    assert_eq!(patched.item_key, "PATCHAB2");
    assert_eq!(patched.new_version, 4);

    let deleted = service.delete_item("DELETAB2", 7).await.expect("delete_item should succeed");
    assert_eq!(deleted.item_key, "DELETAB2");
    assert_eq!(deleted.new_version, 8);

    let created_note =
        service.create_note("PARENT01", "<p>Gateway note</p>", None).await.expect("create_note should succeed");
    assert_eq!(created_note.item_key, "NOTE0001");
    assert_eq!(created_note.new_version, 9);

    let outcomes = service
        .execute_item_operations(
            &[ItemOperation::CreateNote {
                parent_item_key: "PARENT02".to_owned(),
                note_html: "<p>Batch note</p>".to_owned(),
            }],
            &WriteOptions::default(),
        )
        .await;
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, WriteOutcomeStatus::Success);
    assert_eq!(outcomes[0].op, "create_note");
    assert_eq!(outcomes[0].target_key.as_deref(), Some("NOTE0001"));
}

/// Regression: the generated item types used to drop every field they do not declare, so a
/// `create_item` or `patch_item` of `zotero_write_items` silently lost `DOI`, `date`,
/// `publicationTitle` and the other type-specific fields.
#[tokio::test]
async fn item_operations_keep_type_specific_fields() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();
    mock_remote_auth(&server, api_key);
    let item = serde_json::json!({
        "itemType": "journalArticle", "title": "T", "DOI": "10.1000/xyz", "date": "2020",
        "publicationTitle": "Journal", "journalAbbreviation": "J.", "extra": "PMID: 1"
    });
    let created = server.mock(|when, then| {
        when.method(POST).path("/users/0/items").json_body(serde_json::json!([item.clone()]));
        let mut response = types::MultiWriteResponse::default();
        response.success.insert("0".to_owned(), "NEWITEM2".to_owned());
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "5").json_body_obj(&response);
    });
    let fields = serde_json::json!({"DOI": "10.1000/abc", "volume": "7", "extra": "x"});
    // `false` detaches an attachment or note from its parent; empty lists clear tags and collections.
    let detach = serde_json::json!({"parentItem": false, "tags": [], "collections": []});
    let detached = server.mock(|when, then| {
        when.method(PATCH).path("/users/0/items/CHILDAB2").json_body(detach.clone());
        then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "8");
    });
    let patched = server.mock(|when, then| {
        when.method(PATCH).path("/users/0/items/PATCHAB2").json_body(fields.clone());
        then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "7");
    });
    let mut reads = Vec::new();
    for key in ["PATCHAB2", "CHILDAB2"] {
        let body =
            serde_json::to_value(crate::zotero::test_fixtures::item(key, 6, "journalArticle", "T")).expect("item");
        reads.push(server.mock(move |when, then| {
            when.method(GET).path(format!("/users/0/items/{key}"));
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "6").json_body(body);
        }));
    }
    let driver = ZoteroDriver::new(
        &config_at(&server.base_url(), Some(api_key)),
        TransportEnablement {
            local: false,
            remote: true,
        },
    )
    .await
    .expect("driver should construct");
    let service = driver.write_service().await.expect("remote write service should be available");
    let outcomes = service
        .execute_item_operations(
            &[
                ItemOperation::CreateItem {
                    item: item.clone(),
                },
                ItemOperation::PatchItem {
                    item_key: "PATCHAB2".to_owned(),
                    changes: crate::zotero::contracts::PatchChanges {
                        fields: fields.clone(),
                    },
                },
                ItemOperation::PatchItem {
                    item_key: "CHILDAB2".to_owned(),
                    changes: crate::zotero::contracts::PatchChanges {
                        fields: detach.clone(),
                    },
                },
            ],
            &WriteOptions::default(),
        )
        .await;
    assert!(outcomes.iter().all(|outcome| outcome.status == WriteOutcomeStatus::Success), "{outcomes:?}");
    created.assert();
    patched.assert();
    detached.assert();
    reads.iter_mut().for_each(httpmock::Mock::delete);

    // Typed reads keep them too.
    server.mock(|when, then| {
        when.method(GET).path("/users/0/items/PATCHAB2");
        then.status(200)
            .header(LAST_MODIFIED_VERSION_HEADER, "6")
            .json_body(serde_json::json!({"key": "PATCHAB2", "version": 6, "data": item.clone()}));
    });
    let read = driver.read_service().expect("read service").get_item("PATCHAB2").await.expect("read");
    assert_eq!(serde_json::to_value(&read.data.data).expect("serialize"), item, "reads keep every field");
}

/// Regression: Zotero answers the upload registration with 204 No Content, which the generated
/// operation reports as an unexpected response; `attach_file` used to fail on it after the upload.
/// It also reported the version before the registration, so the next write with it conflicted.
#[tokio::test]
async fn attach_file_accepts_the_204_that_registers_the_upload() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();
    mock_remote_auth(&server, api_key);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("paper.pdf");
    std::fs::write(&path, b"%PDF-1.4 test").expect("file");
    let created = server.mock(|when, then| {
        // Zotero needs `linkMode` before `filename`: the filename follows in a patch.
        when.method(POST)
            .path("/users/0/items")
            .body_includes("\"itemType\":\"attachment\"")
            .body_excludes("\"filename\"");
        let mut response = types::MultiWriteResponse::default();
        response.success.insert("0".to_owned(), "ATTACHAB".to_owned());
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "5").json_body_obj(&response);
    });
    let named = server.mock(|when, then| {
        when.method(httpmock::Method::PATCH)
            .path("/users/0/items/ATTACHAB")
            .header("If-Unmodified-Since-Version", "5")
            .body_includes("\"filename\":\"paper.pdf\"");
        then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "6");
    });
    let authorized = server.mock(|when, then| {
        when.method(POST).path("/users/0/items/ATTACHAB/file").body_includes("md5=");
        then.status(200).json_body(serde_json::json!({"url": server.url("/upload"), "contentType": "application/pdf",
                                                      "prefix": "P", "suffix": "S", "uploadKey": "UPKEY"}));
    });
    let uploaded = server.mock(|when, then| {
        when.method(POST).path("/upload").body("P%PDF-1.4 testS");
        then.status(201);
    });
    let registered = server.mock(|when, then| {
        when.method(POST).path("/users/0/items/ATTACHAB/file").body_includes("upload=UPKEY");
        then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "7");
    });
    let driver = ZoteroDriver::new(
        &config_at(&server.base_url(), Some(api_key)),
        TransportEnablement {
            local: false,
            remote: true,
        },
    )
    .await
    .expect("driver should construct");
    let service = driver.write_service().await.expect("remote write service should be available");
    let attached = service
        .execute_attachment_operations(
            &[crate::zotero::contracts::AttachmentOperation::AttachFile {
                parent_item_key: "PARENTAB".to_owned(),
                file_path: path.to_string_lossy().into_owned(),
                title: None,
            }],
            &WriteOptions::default(),
        )
        .await;
    assert_eq!(attached[0].status, WriteOutcomeStatus::Success, "{attached:?}");
    assert_eq!(attached[0].new_version, Some(7), "the version after the registration");
    for mock in [&created, &named, &authorized, &uploaded, &registered] {
        mock.assert();
    }
}

#[tokio::test]
async fn update_relations_preserves_single_targets_and_rejects_multi_target_current_values() {
    let api_key = "relation-test-key";
    let server = httpmock::MockServer::start();
    let mut single = item("RELATE23", 3, "journalArticle", "Relation test");
    single.data.relations = Some(types::ReadRelations::from(std::collections::HashMap::from([(
        "existing".to_owned(),
        types::ReadRelationValue::String("https://example.test/old".to_owned()),
    )])));
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"RELATE23".parse().expect("valid item key"))
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.ok(&single).into_inner();
    });
    let expected = types::ItemPatch {
        relations: Some(types::Relations::from(std::collections::HashMap::from([
            ("existing".to_owned(), "https://example.test/old".to_owned()),
            ("added".to_owned(), "https://example.test/new".to_owned()),
        ]))),
        ..Default::default()
    };
    let single_patch = server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"RELATE23".parse().expect("valid item key"))
            .if_unmodified_since_version(3)
            .zotero_api_key(api_key)
            .zotero_api_version(3)
            .body(&expected);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
    });

    let service = remote_service_for_test(&server, api_key);
    let addition = crate::zotero::contracts::Relation {
        predicate: "added".to_owned(),
        target: "https://example.test/new".to_owned(),
    };
    let result = service
        .update_relations("RELATE23", 3, Some(std::slice::from_ref(&addition)), None)
        .await
        .expect("single-target current relations remain writable");
    assert_eq!(result.new_version, 4);
    single_patch.assert();

    let mut multiple = item("RELATE24", 5, "journalArticle", "Multi relation");
    multiple.data.relations = Some(types::ReadRelations::from(std::collections::HashMap::from([(
        "existing".to_owned(),
        types::ReadRelationValue::Array(vec!["https://example.test/one".into(), "https://example.test/two".into()]),
    )])));
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"RELATE24".parse().expect("valid item key"))
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.ok(&multiple).into_inner();
    });
    let multi_patch = server.mock(|when, then| {
        when.method(PATCH).path("/users/0/items/RELATE24");
        then.status(204);
    });
    let error = service
        .update_relations("RELATE24", 5, Some(std::slice::from_ref(&addition)), None)
        .await
        .expect_err("multi-target current values must not be truncated into a write");
    assert!(
        matches!(error, crate::zotero::contracts::WriteError::Config(message) if message.contains("multi-target") && message.contains("existing"))
    );
    assert_eq!(multi_patch.calls(), 0, "unsupported current values fail before PATCH");
}

#[tokio::test]
async fn shared_single_client_throttles_many_distinct_service_callers_concurrently() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();
    let delay = Duration::from_millis(90);

    let item_a = item("ABCD2345", 10, "book", "Shared A");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"ABCD2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&item_a).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "10").delay(delay);
    });

    let item_b = item("EFGH2345", 11, "book", "Shared B");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"EFGH2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&item_b).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11").delay(delay);
    });

    let search_a = vec![item("SRCHA001", 12, "book", "Search A")];
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("shared-a").zotero_api_version(3);
        then.ok(&search_a.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12").delay(delay);
    });

    let search_b = vec![item("SRCHB001", 13, "book", "Search B")];
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("shared-b").zotero_api_version(3);
        then.ok(&search_b.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13").delay(delay);
    });

    let children_a = vec![item("CHLDA001", 14, "note", "Child A")];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JKLM2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&children_a).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "14").delay(delay);
    });

    let children_b = vec![item("CHLDB001", 15, "note", "Child B")];
    server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"NPQR2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&children_b).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "15").delay(delay);
    });

    let collection_items = vec![item("COLLA001", 16, "book", "Collection item")];
    server.list_collection_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .collection_key(&"STUV2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&collection_items).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "16").delay(delay);
    });

    let tags: Vec<types::Tag> = Vec::new();
    server.list_tags(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
        then.ok(&tags).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "17").delay(delay);
    });

    let fulltext = types::FulltextContent {
        content: "shared fulltext".to_owned(),
        indexed_chars: Some(14),
        total_chars: Some(14),
        indexed_pages: None,
        total_pages: None,
    };
    server.get_item_fulltext(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"WXYZ2345".parse().expect("valid key"))
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.ok(&fulltext).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "18").delay(delay);
    });

    let patch = types::ItemPatch {
        title: Some("Updated in shared test".to_owned()),
        ..Default::default()
    };
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"ABCD6789".parse().expect("valid key"))
            .if_unmodified_since_version(1)
            .zotero_api_key(api_key)
            .zotero_api_version(3)
            .body(&patch);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "19").delay(delay);
    });

    server.delete_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"EFGH6789".parse().expect("valid key"))
            .if_unmodified_since_version(1)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "20").delay(delay);
    });

    let mut create_resp = types::MultiWriteResponse::default();
    create_resp.success.insert("0".to_owned(), "NEW00001".to_owned());
    server.create_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .if_unmodified_since_version(1)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.ok(&create_resp).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "21").delay(delay);
    });

    let (local, remote) =
        shared_services_over_shared_remote_client_with_policy(&server, api_key, &fast_remote_policy_for_tests());
    let barrier = Arc::new(Barrier::new(12));
    let started = Instant::now();
    let mut joins = Vec::new();

    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.get_item("ABCD2345").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.search_items("shared-a").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.get_item_children_filtered("JKLM2345", None).await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.get_collection_items("STUV2345").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.list_tags().await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let local = local.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            local.get_item_fulltext("WXYZ2345").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote.get_item("EFGH2345").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote.search_items("shared-b").await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote.get_item_children_filtered("NPQR2345", None).await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        let patch = patch.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote.patch_item("ABCD6789", 1, patch).await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote.delete_item("EFGH6789", 1).await.map(|_| ()).map_err(|e| e.to_string())
        }));
    }
    {
        let barrier = Arc::clone(&barrier);
        let remote = remote.clone();
        joins.push(tokio::spawn(async move {
            barrier.wait().await;
            remote
                .create_item(item_data("book", "Created via shared client"), Some(1))
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }));
    }

    for join in joins {
        join.await.expect("task should join").expect("shared-client caller should succeed");
    }

    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(220),
        "shared remote policy gate should throttle 12 delayed callers through <=4 in-flight batches; elapsed={elapsed:?}"
    );
}

#[tokio::test]
async fn shared_single_client_retries_retryable_service_methods_but_not_post() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();

    let get_item_retry = server.mock(|when, then| {
        when.method(GET).path("/users/0/items/STUV6789");
        then.status(500);
    });
    let patch_retry = server.mock(|when, then| {
        when.method(PATCH)
            .path("/users/0/items/WXYZ6789")
            .header("if-unmodified-since-version", "1")
            .header("zotero-api-key", api_key);
        then.status(500);
    });
    let delete_retry = server.mock(|when, then| {
        when.method(DELETE)
            .path("/users/0/items/QRST6789")
            .header("if-unmodified-since-version", "1")
            .header("zotero-api-key", api_key);
        then.status(500);
    });
    let create_post = server.mock(|when, then| {
        when.method(POST)
            .path("/users/0/items")
            .header("if-unmodified-since-version", "1")
            .header("zotero-api-key", api_key);
        then.status(500);
    });

    let (local, remote) =
        shared_services_over_shared_remote_client_with_policy(&server, api_key, &fast_remote_policy_for_tests());

    assert!(local.get_item("STUV6789").await.is_err());
    let patch = types::ItemPatch {
        title: Some("retry patch".to_owned()),
        ..Default::default()
    };
    assert!(remote.patch_item("WXYZ6789", 1, patch).await.is_err());
    assert!(remote.delete_item("QRST6789", 1).await.is_err());
    assert!(remote.create_item(item_data("book", "retry create"), Some(1)).await.is_err());

    assert_eq!(get_item_retry.calls_async().await, 3);
    assert_eq!(patch_retry.calls_async().await, 3);
    assert_eq!(delete_retry.calls_async().await, 3);
    assert_eq!(create_post.calls_async().await, 1);
}

#[tokio::test]
async fn shared_single_client_retry_after_pause_blocks_follow_up_other_caller() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();

    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("rate-limited").zotero_api_version(3);
        then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
    });

    let patch = types::ItemPatch {
        title: Some("after retry-after".to_owned()),
        ..Default::default()
    };
    server.patch_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"JKLM6789".parse().expect("valid key"))
            .if_unmodified_since_version(1)
            .zotero_api_key(api_key)
            .zotero_api_version(3)
            .body(&patch);
        then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "22");
    });

    let (local, remote) =
        shared_services_over_shared_remote_client_with_policy(&server, api_key, &one_attempt_remote_policy_for_tests());
    let _ = local.search_items("rate-limited").await;

    let start = Instant::now();
    remote.patch_item("JKLM6789", 1, patch).await.expect("follow-up caller should succeed after pause");
    assert!(start.elapsed() >= Duration::from_millis(700));
}

#[tokio::test]
async fn shared_single_client_backoff_pause_blocks_follow_up_other_caller() {
    let api_key = "test-key";
    let server = httpmock::MockServer::start();

    let first = item("NPQR6789", 30, "book", "Backoff trigger");
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"NPQR6789".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&first).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "30").header("Backoff", "1");
    });

    let tags: Vec<types::Tag> = Vec::new();
    server.list_tags(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
        then.ok(&tags).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "31");
    });

    let (local, remote) =
        shared_services_over_shared_remote_client_with_policy(&server, api_key, &one_attempt_remote_policy_for_tests());
    remote.get_item("NPQR6789").await.expect("backoff trigger caller should succeed");

    let start = Instant::now();
    local.list_tags().await.expect("follow-up caller should succeed after backoff pause");
    assert!(start.elapsed() >= Duration::from_millis(700));
}

// ---------------------------------------------------------------------------
// Rate-limited creates (`local-first-writes` D8): write-token retries
// ---------------------------------------------------------------------------

/// A create answered first with `status` (and `Retry-After` when given), then with success; returns
/// the remote service and the write tokens of the attempts.
fn create_answered_first_with<'a>(
    server: &'a httpmock::MockServer,
    status: u16,
    retry_after: Option<&'static str>,
) -> (ZoteroService<RemoteClient>, Arc<std::sync::Mutex<Vec<String>>>, httpmock::Mock<'a>) {
    let tokens = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&tokens);
    server.mock(move |when, then| {
        when.method(POST).path("/users/0/items").is_true(move |request| {
            let token = request
                .headers()
                .get("zotero-write-token")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            let mut seen = seen.lock().expect("tokens");
            seen.push(token);
            seen.len() == 1
        });
        let then = then.status(status);
        if let Some(retry_after) = retry_after {
            then.header("Retry-After", retry_after);
        }
    });
    let created = server.mock(|when, then| {
        when.method(POST).path("/users/0/items");
        then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "5").json_body(serde_json::json!({
            "successful": {}, "success": {"0": "NEWK2345"}, "unchanged": {}, "failed": {}
        }));
    });
    let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy_for_tests());
    let service = ZoteroService::new(
        RemoteClient::from_shared_client_for_tests(client),
        &config_at(&server.base_url(), Some("k")),
        0,
    );
    (service, tokens, created)
}

#[tokio::test]
async fn a_rate_limited_create_is_resent_with_the_same_write_token_after_retry_after() {
    let server = httpmock::MockServer::start();
    // `createItems` declares no 429: it arrives as an unexpected response, whose headers count.
    let (service, tokens, created) = create_answered_first_with(&server, 429, Some("1"));
    let started = Instant::now();
    let result = service.create_item(item_data("book", "rate limited"), None).await.expect("created on the retry");
    assert_eq!(result.item_key, "NEWK2345");
    assert!(started.elapsed() >= Duration::from_millis(900), "the retry waited for Retry-After");
    created.assert_calls(1);
    let tokens = tokens.lock().expect("tokens").clone();
    assert_eq!(tokens.len(), 2, "one 429 and one resend: {tokens:?}");
    assert!(!tokens[0].is_empty() && tokens[0] == tokens[1], "the resend carries the same write token");
}

#[tokio::test]
async fn a_503_create_is_resent_only_with_retry_after() {
    let server = httpmock::MockServer::start();
    let (service, tokens, created) = create_answered_first_with(&server, 503, Some("0"));
    service.create_item(item_data("book", "unavailable"), None).await.expect("created on the retry");
    created.assert_calls(1);
    assert_eq!(tokens.lock().expect("tokens").len(), 2);

    let server = httpmock::MockServer::start();
    let (service, tokens, created) = create_answered_first_with(&server, 503, None);
    let error = service.create_item(item_data("book", "unavailable"), None).await.expect_err("not resent");
    assert!(
        matches!(
            error,
            crate::zotero::contracts::WriteError::Api {
                status: 503,
                ..
            }
        ),
        "{error:?}"
    );
    created.assert_calls(0);
    assert_eq!(tokens.lock().expect("tokens").len(), 1);
}

#[tokio::test]
async fn a_create_after_a_transport_error_is_not_resent() {
    // Nothing listens on the discard port: a connection error, which may have reached Zotero.
    let client = Client::new(Source::Remote, "http://127.0.0.1:9", &fast_remote_policy_for_tests());
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sdk = client.sdk().clone();
    let counted = Arc::clone(&attempts);
    let result = client
        .execute(crate::zotero::client::RequestClass::create(), move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let sdk = sdk.clone();
            async move {
                sdk.create_items()
                    .library_type(types::LibraryType::Users)
                    .library_id(0)
                    .zotero_api_version(3)
                    .body(vec![item_data("book", "x")])
                    .send()
                    .await
            }
        })
        .await;
    assert!(result.is_err());
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_412_for_a_repeated_write_token_says_already_written() {
    let server = httpmock::MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/users/0/items");
        then.status(412);
    });
    let service = remote_service_for_test(&server, "k");
    let error = service.create_item(item_data("book", "repeat"), None).await.expect_err("412");
    assert!(
        matches!(&error, crate::zotero::contracts::WriteError::Api { status: 412, message } if message.contains("already written")),
        "{error:?}"
    );
    // With a library version precondition instead of a token, a 412 stays a conflict.
    let error = service.create_item(item_data("book", "versioned"), Some(3)).await.expect_err("412");
    assert!(
        matches!(
            error,
            crate::zotero::contracts::WriteError::Conflict {
                expected_version: 3,
                ..
            }
        ),
        "{error:?}"
    );
}
