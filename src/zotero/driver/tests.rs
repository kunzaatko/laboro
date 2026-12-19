use std::num::NonZeroU64;

use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::LibraryType;
use crate::zotero::{config::ZoteroConfig, transport::LAST_MODIFIED_VERSION_HEADER};

use crate::zotero::client::no_throttle_no_backoff_policies;
use tracing_test::traced_test;

use super::{
    DriverError, LocalClient, RemoteClient, SelectedReadService, Source, TransportEnablement, ZoteroDriver,
    build_client,
};

mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
use generated::MockServerExt;

fn config_at(url: &str, api_key: Option<&str>) -> ZoteroConfig {
    config_at_urls(url, url, api_key)
}

fn config_at_urls(local_url: &str, web_url: &str, api_key: Option<&str>) -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: local_url.parse().expect("valid base URL"),
        web_base_url: web_url.parse().expect("valid base URL"),
        api_key: api_key.map(str::to_owned),
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
    }
}

fn mock_versions_ok_local(server: &httpmock::MockServer) {
    let limit = NonZeroU64::new(1).expect("1 is non-zero");
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
    });
}

fn mock_versions_ok_remote(server: &httpmock::MockServer, api_key: &str) {
    let limit = NonZeroU64::new(1).expect("1 is non-zero");
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
    });
}

fn mock_get_current_key_ok(server: &httpmock::MockServer, api_key: &str) {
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
}

#[tokio::test]
async fn local_health_check_uses_json_format_and_deserializes_populated_array() {
    // Regression for the local read-backend failure: the health check used
    // `format=versions`, which returns a key→version JSON *object* that the
    // generated SDK (typed as `Vec<Item>`) cannot deserialize, surfacing as
    // `invalid response payload`. The check must use `format=json` so the
    // body is an array of `Item`s.
    //
    // Serve a realistic populated `format=json` array (the real Zotero
    // shape), not an empty array, so actual Item deserialization runs.
    let server = httpmock::MockServer::start();
    let limit = NonZeroU64::new(1).expect("1 is non-zero");
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        then.into_inner()
            .json_body(serde_json::json!([{
                "key": "FRT5DEPM",
                "version": 9510,
                "data": { "itemType": "journalArticle", "title": "Test" }
            }]))
            .header(LAST_MODIFIED_VERSION_HEADER, "9634");
    });

    let _ = LocalClient::validate(
        build_client(Source::Local, &server.base_url(), &no_throttle_no_backoff_policies()),
        LibraryType::Users,
        0,
    )
    .await
    .expect("local health check must succeed against a populated format=json array");
}

#[tokio::test]
async fn typed_local_client_validate_success_and_failure_paths() {
    let ok_server = httpmock::MockServer::start();
    mock_versions_ok_local(&ok_server);
    LocalClient::validate(
        build_client(Source::Local, &ok_server.base_url(), &no_throttle_no_backoff_policies()),
        LibraryType::Users,
        0,
    )
    .await
    .expect("local validation should succeed with 200 + version header");

    let missing_header_server = httpmock::MockServer::start();
    let limit = NonZeroU64::new(1).expect("1 is non-zero");
    missing_header_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty);
    });
    let missing_header_err = match LocalClient::validate(
        build_client(Source::Local, &missing_header_server.base_url(), &no_throttle_no_backoff_policies()),
        LibraryType::Users,
        0,
    )
    .await
    {
        Ok(_) => panic!("missing Last-Modified-Version must fail local validation"),
        Err(err) => err,
    };
    assert!(missing_header_err.to_string().contains("Last-Modified-Version"));

    let status_fail_server = httpmock::MockServer::start();
    status_fail_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    assert!(
        LocalClient::validate(
            build_client(Source::Local, &status_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            LibraryType::Users,
            0
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn typed_remote_authenticate_success_and_failure_paths() {
    let api_key = "test-key";

    let ok_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&ok_server, api_key);
    mock_versions_ok_remote(&ok_server, api_key);
    RemoteClient::authenticate(
        build_client(Source::Remote, &ok_server.base_url(), &no_throttle_no_backoff_policies()),
        api_key,
        LibraryType::Users,
        0,
    )
    .await
    .expect("remote auth should succeed with key check and versions check");

    let key_fail_server = httpmock::MockServer::start();
    key_fail_server.get_current_key(|when, then| {
        when.zotero_api_key(api_key).zotero_api_version(3);
        then.into_inner().status(401);
    });
    assert!(
        RemoteClient::authenticate(
            build_client(Source::Remote, &key_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            api_key,
            LibraryType::Users,
            0
        )
        .await
        .is_err()
    );

    let library_fail_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&library_fail_server, api_key);
    library_fail_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    assert!(
        RemoteClient::authenticate(
            build_client(Source::Remote, &library_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            api_key,
            LibraryType::Users,
            0
        )
        .await
        .is_err()
    );

    let missing_header_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&missing_header_server, api_key);
    missing_header_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_key(api_key)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty);
    });
    let err = match RemoteClient::authenticate(
        build_client(Source::Remote, &missing_header_server.base_url(), &no_throttle_no_backoff_policies()),
        api_key,
        LibraryType::Users,
        0,
    )
    .await
    {
        Ok(_) => panic!("missing Last-Modified-Version must fail remote auth"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("Last-Modified-Version"));
}

#[tokio::test]
async fn read_service_selection_honors_enablement_and_fallback_rules() {
    let api_key = "test-key";

    let local_only_server = httpmock::MockServer::start();
    mock_versions_ok_local(&local_only_server);
    let local_only = ZoteroDriver::new(
        &config_at(&local_only_server.base_url(), Some(api_key)),
        TransportEnablement {
            local: true,
            remote: false,
        },
    )
    .await
    .expect("driver should construct");
    match local_only.read_service().expect("local backend should be available") {
        SelectedReadService::Local(_) => {}
        SelectedReadService::Remote(_) => panic!("local-only enablement must select local read backend"),
    }

    let remote_only_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&remote_only_server, api_key);
    mock_versions_ok_remote(&remote_only_server, api_key);
    let remote_only = ZoteroDriver::new(
        &config_at(&remote_only_server.base_url(), Some(api_key)),
        TransportEnablement {
            local: false,
            remote: true,
        },
    )
    .await
    .expect("driver should construct");
    match remote_only.read_service().expect("remote backend should be available") {
        SelectedReadService::Remote(_) => {}
        SelectedReadService::Local(_) => panic!("remote-only enablement must select remote read backend"),
    }

    let disabled = ZoteroDriver::new(
        &config_at("http://127.0.0.1:1", Some(api_key)),
        TransportEnablement {
            local: false,
            remote: false,
        },
    )
    .await
    .expect("driver should construct even with both transports disabled");
    assert!(matches!(disabled.read_service(), Err(DriverError::NoReadBackend)));

    let local_fail_server = httpmock::MockServer::start();
    local_fail_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    let remote_ok_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&remote_ok_server, api_key);
    mock_versions_ok_remote(&remote_ok_server, api_key);
    let local_fail_remote_ok = ZoteroDriver::new(
        &config_at_urls(&local_fail_server.base_url(), &remote_ok_server.base_url(), Some(api_key)),
        TransportEnablement::all(),
    )
    .await
    .expect("driver should construct");
    match local_fail_remote_ok.read_service().expect("remote fallback should be selected") {
        SelectedReadService::Remote(_) => {}
        SelectedReadService::Local(_) => panic!("local failure should fall back to authenticated remote"),
    }

    let local_ok_server = httpmock::MockServer::start();
    mock_versions_ok_local(&local_ok_server);
    let remote_fail_server = httpmock::MockServer::start();
    remote_fail_server.get_current_key(|when, then| {
        when.zotero_api_key(api_key).zotero_api_version(3);
        then.into_inner().status(401);
    });
    let local_ok_remote_fail = ZoteroDriver::new(
        &config_at_urls(&local_ok_server.base_url(), &remote_fail_server.base_url(), Some(api_key)),
        TransportEnablement::all(),
    )
    .await
    .expect("driver should construct");
    match local_ok_remote_fail.read_service().expect("validated local should be retained") {
        SelectedReadService::Local(_) => {}
        SelectedReadService::Remote(_) => panic!("remote auth failure must retain validated local backend"),
    }
}

#[tokio::test]
async fn indexing_source_facade_separates_metadata_resolution_and_web_stream_execution() {
    use crate::zotero::indexing::IndexingSource;
    use crate::zotero::indexing_source::{AttachmentSource, ItemSelector};
    use futures::StreamExt;

    let api_key = "facade-test-secret";
    let local_server = httpmock::MockServer::start();
    mock_versions_ok_local(&local_server);
    local_server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&driver_parent_item()).into_inner();
    });
    local_server.list_item_children(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"PARENTAB".parse().expect("valid key"))
            .item_type("attachment")
            .zotero_api_version(3);
        then.ok(&vec![driver_pdf_attachment()]).into_inner();
    });
    let local_file_probe = local_server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
        then.status(404);
    });

    let web_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&web_server, api_key);
    mock_versions_ok_remote(&web_server, api_key);
    let web_download = web_server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
        then.status(200).header("Content-Type", "application/pdf").body("%PDF-from-web");
    });
    let driver = ZoteroDriver::new(
        &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
        TransportEnablement::all(),
    )
    .await
    .expect("both configured source transports validate");

    assert_eq!(IndexingSource::library(&driver).library_id, 0);
    assert!(!format!("{driver:?}").contains(api_key), "Debug output must not reveal API credentials");
    let parent = driver
        .resolve_parent(&ItemSelector::Key("PARENTAB".to_owned()))
        .await
        .expect("parent metadata resolves locally");
    let mut attachment_metadata = driver.attachment_metadata(&parent).await.expect("metadata read succeeds");
    assert_eq!(attachment_metadata.len(), 1);
    let metadata = attachment_metadata
        .pop()
        .expect("one attachment resolution")
        .result
        .expect("fresh attachment metadata is valid");
    local_file_probe.assert_calls(0);
    web_download.assert_calls(0);

    let target = driver
        .resolve_attachment_bytes(&metadata)
        .await
        .expect("local missing bytes fall back to a deferred Web descriptor");
    assert!(matches!(target.source, AttachmentSource::WebBinary { .. }));
    local_file_probe.assert_calls(1);
    web_download.assert_calls(0);

    let stream = driver.open_web_stream(&target).await.expect("execution opens the Web stream");
    let chunks = stream.collect::<Vec<_>>().await;
    let bytes = chunks.into_iter().collect::<Result<Vec<_>, _>>().expect("plain byte chunks");
    assert_eq!(bytes.concat(), b"%PDF-from-web");
    web_download.assert_calls(1);
}

#[tokio::test]
async fn indexing_parent_ambiguity_does_not_fall_back_to_a_different_web_match() {
    use crate::zotero::indexing::IndexingSource;
    use crate::zotero::indexing_source::ItemSelector;

    let api_key = "ambiguity-test-secret";
    let local_server = httpmock::MockServer::start();
    mock_versions_ok_local(&local_server);
    let second = types::Item {
        key: "PARENTXY".to_owned(),
        data: types::ReadItemData {
            key: Some("PARENTXY".to_owned()),
            ..driver_parent_item().data
        },
        ..driver_parent_item()
    };
    local_server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("q", "A paper")
            .query_param("qmode", "everything");
        then.status(200)
            .header("Total-Results", "0")
            .header("Content-Type", "application/json")
            .json_body(serde_json::json!([]));
    });
    local_server.mock(|when, then| {
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("q", "a paper")
            .query_param("qmode", "titleCreatorYear")
            .query_param("start", "0");
        then.status(200)
            .header("Total-Results", "2")
            .header("Content-Type", "application/json")
            .json_body(serde_json::to_value(vec![driver_parent_item(), second]).expect("serialize title results"));
    });

    let web_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&web_server, api_key);
    mock_versions_ok_remote(&web_server, api_key);
    let web_search = web_server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("q", "a paper");
        then.status(200)
            .header("Content-Type", "application/json")
            .json_body(serde_json::to_value(vec![driver_parent_item()]).expect("serialize title result"));
    });
    let driver = ZoteroDriver::new(
        &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
        TransportEnablement::all(),
    )
    .await
    .expect("both configured source transports validate");

    let error = driver
        .resolve_parent(&ItemSelector::parse("A paper"))
        .await
        .expect_err("local title ambiguity is a domain result, not a transport failure");
    assert!(matches!(error, crate::zotero::indexing_service::IndexingSourceError::AmbiguousTitle { .. }));
    web_search.assert_calls(0);
}

fn driver_parent_item() -> types::Item {
    types::Item {
        data: types::ReadItemData {
            item_type: "journalArticle".into(),
            key: Some("PARENTAB".into()),
            title: Some("A paper".into()),
            version: Some(3),
            ..Default::default()
        },
        key: "PARENTAB".into(),
        version: 3,
        ..Default::default()
    }
}

fn driver_pdf_attachment() -> types::Item {
    let mut item = driver_parent_item();
    item.key = "TARGET34".into();
    item.version = 2;
    item.data = types::ReadItemData {
        item_type: "attachment".into(),
        key: Some("TARGET34".into()),
        parent_item: Some("PARENTAB".into()),
        title: Some("A paper.pdf".into()),
        version: Some(2),
        link_mode: Some("imported_file".into()),
        content_type: Some("application/pdf".into()),
        filename: Some("A paper.pdf".into()),
        md5: Some("a1b2c3d4e5f60718293a4b5c6d7e8f90".into()),
        ..Default::default()
    };
    item
}

#[tokio::test]
async fn without_local_writes_the_write_service_is_remote_and_errors_without_authenticated_remote() {
    let api_key = "test-key";

    let ok_server = httpmock::MockServer::start();
    mock_versions_ok_local(&ok_server);
    mock_get_current_key_ok(&ok_server, api_key);
    mock_versions_ok_remote(&ok_server, api_key);
    let with_remote = ZoteroDriver::new(&config_at(&ok_server.base_url(), Some(api_key)), TransportEnablement::all())
        .await
        .expect("driver should construct");
    with_remote.write_service().await.expect("authenticated remote should enable writes");

    let no_remote = ZoteroDriver::new(
        &config_at(&ok_server.base_url(), Some(api_key)),
        TransportEnablement {
            local: true,
            remote: false,
        },
    )
    .await
    .expect("driver should construct");
    assert!(matches!(no_remote.write_service().await, Err(DriverError::NoWriteBackend(_))));

    let auth_fail_server = httpmock::MockServer::start();
    mock_versions_ok_local(&auth_fail_server);
    auth_fail_server.get_current_key(|when, then| {
        when.zotero_api_key(api_key).zotero_api_version(3);
        then.into_inner().status(401);
    });
    let auth_fail =
        ZoteroDriver::new(&config_at(&auth_fail_server.base_url(), Some(api_key)), TransportEnablement::all())
            .await
            .expect("driver should construct");
    assert!(matches!(auth_fail.write_service().await, Err(DriverError::NoWriteBackend(_))));
}

#[traced_test]
#[tokio::test]
async fn verification_failures_log_expected_levels_and_never_include_api_key() {
    let secret = "super-secret-api-key";
    let logs_contain_field = |field: &str, value: &str| {
        logs_contain(&format!("{field}={value}")) || logs_contain(&format!("{field}=\"{value}\""))
    };

    let local_fail_server = httpmock::MockServer::start();
    local_fail_server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        then.into_inner().status(500);
    });

    let _ = ZoteroDriver::new(
        &config_at(&local_fail_server.base_url(), Some(secret)),
        TransportEnablement {
            local: true,
            remote: false,
        },
    )
    .await
    .expect("driver should construct when local verification fails");

    let remote_fail_server = httpmock::MockServer::start();
    remote_fail_server.get_current_key(|when, then| {
        when.zotero_api_key(secret).zotero_api_version(3);
        then.into_inner().status(401);
    });

    let _ = ZoteroDriver::new(
        &config_at(&remote_fail_server.base_url(), Some(secret)),
        TransportEnablement {
            local: false,
            remote: true,
        },
    )
    .await
    .expect("driver should construct when remote verification fails");

    assert!(logs_contain("ERROR"), "local verification failure should log at ERROR level");
    assert!(logs_contain("WARN"), "remote verification failure should log at WARN level");
    assert!(logs_contain("local Zotero transport validation failed"), "expected local validation failure message");
    assert!(logs_contain_field("source", "local"), "expected source=local field");
    assert!(logs_contain_field("stage", "validation"), "expected stage=validation field");
    assert!(
        logs_contain("remote Zotero transport verification failed"),
        "expected remote verification failure message"
    );
    assert!(logs_contain_field("source", "remote"), "expected source=remote field");
    assert!(logs_contain_field("stage", "verification"), "expected stage=verification field");
    assert!(!logs_contain(secret), "logs must not contain API key material");
}

#[tokio::test]
async fn verification_failures_do_not_surface_api_key_in_error_strings() {
    let secret = "super-secret-api-key";
    let server = httpmock::MockServer::start();

    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        then.into_inner().status(500);
    });
    server.get_current_key(|when, then| {
        when.zotero_api_key(secret).zotero_api_version(3);
        then.into_inner().status(401);
    });

    let driver = ZoteroDriver::new(&config_at(&server.base_url(), Some(secret)), TransportEnablement::all())
        .await
        .expect("driver should construct even when verification fails");

    let read_err = match driver.read_service() {
        Ok(_) => panic!("both verifications failed, no read backend expected"),
        Err(err) => err,
    };
    let write_err = match driver.write_service().await {
        Ok(_) => panic!("no authenticated remote means no write backend"),
        Err(err) => err,
    };

    let read_msg = read_err.to_string();
    let write_msg = write_err.to_string();
    assert!(!read_msg.contains(secret));
    assert!(!write_msg.contains(secret));
}

#[tokio::test]
async fn item_keys_missing_locally_are_read_from_the_web_together() {
    use crate::zotero::indexing::IndexingSource;

    let api_key = "batch-fallback-secret";
    let local_server = httpmock::MockServer::start();
    mock_versions_ok_local(&local_server);
    let local_reads = local_server.mock(|when, then| {
        when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB,WEBONLY2,MISSING3");
        then.status(200)
            .header("Content-Type", "application/json")
            .json_body(serde_json::to_value(vec![driver_parent_item()]).expect("serialize item"));
    });
    let web_server = httpmock::MockServer::start();
    mock_get_current_key_ok(&web_server, api_key);
    mock_versions_ok_remote(&web_server, api_key);
    let web_only = types::Item {
        key: "WEBONLY2".to_owned(),
        data: types::ReadItemData {
            key: Some("WEBONLY2".to_owned()),
            ..driver_parent_item().data
        },
        ..driver_parent_item()
    };
    let web_reads = web_server.mock(|when, then| {
        // Reads carry the API key: a private library answers 403 without it.
        when.method(httpmock::Method::GET)
            .path("/users/0/items")
            .query_param("itemKey", "WEBONLY2,MISSING3")
            .header("Zotero-API-Key", api_key);
        then.status(200)
            .header("Content-Type", "application/json")
            .json_body(serde_json::to_value(vec![web_only]).expect("serialize item"));
    });
    let driver = ZoteroDriver::new(
        &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
        TransportEnablement::all(),
    )
    .await
    .expect("both configured source transports validate");

    let keys = ["PARENTAB", "WEBONLY2", "MISSING3"].map(str::to_owned);
    let resolved = driver.resolve_parent_keys(&keys).await.expect("batched reads succeed");
    local_reads.assert_calls(1);
    web_reads.assert_calls(1);
    let sources: Vec<_> = resolved
        .iter()
        .map(|(key, result)| (key.as_str(), result.as_ref().map(|parent| parent.observation.source).ok()))
        .collect();
    use crate::zotero::indexing_source::ObservationSource;
    assert_eq!(
        sources,
        [("PARENTAB", Some(ObservationSource::Local)), ("WEBONLY2", Some(ObservationSource::Web)), ("MISSING3", None)]
    );
}

// ---------------------------------------------------------------------------
// Write service selection (`local-first-writes` D1, D2, D7): the decision table
// ---------------------------------------------------------------------------

mod write_selection {
    use serde_json::json;

    use super::*;
    use crate::zotero::driver::WriteBackend;
    use crate::zotero::local_write::{LocalKeyStore, LocalWriteError};

    const KEY: &str = "test-key";

    /// The local health check (and the server-ID read before a write), with `server_id` when the
    /// Zotero has a local write API.
    fn local_answers<'a>(local: &'a httpmock::MockServer, server_id: Option<&str>) -> httpmock::Mock<'a> {
        let server_id = server_id.map(str::to_owned);
        local.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/top");
            let then = then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").json_body(serde_json::json!([]));
            if let Some(server_id) = &server_id {
                then.header("Zotero-Server-ID", server_id);
            }
        })
    }

    fn authorize_answers(local: &httpmock::MockServer, status: u16) -> httpmock::Mock<'_> {
        local.mock(move |when, then| {
            when.method(httpmock::Method::POST).path("/local/authorize");
            then.status(status).json_body(json!({"key": "granted", "remember": true}));
        })
    }

    /// A driver over `local` (validated at construction) and, when given, an authenticated `web`.
    async fn driver(
        local: &httpmock::MockServer,
        web: Option<&httpmock::MockServer>,
        keys: &std::path::Path,
        backend: WriteBackend,
    ) -> ZoteroDriver {
        let web_url = match web {
            Some(web) => {
                mock_get_current_key_ok(web, KEY);
                mock_versions_ok_remote(web, KEY);
                web.base_url()
            }
            None => "http://127.0.0.1:9".to_owned(),
        };
        let enablement = TransportEnablement {
            local: true,
            remote: web.is_some(),
        };
        ZoteroDriver::new_with_policies(
            &config_at_urls(&local.base_url(), &web_url, Some(KEY)),
            enablement,
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("driver")
        .with_local_writes(LocalKeyStore::new(keys))
        .with_write_backend(backend)
    }

    fn stored_key(dir: &std::path::Path) {
        std::fs::write(dir.join(crate::zotero::local_write::KEY_FILE), r#"{"keys":{"srv1":"stored"}}"#)
            .expect("key file");
    }

    #[tokio::test]
    async fn auto_writes_locally_when_the_local_api_can_write() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        local_answers(&local, Some("srv1"));
        stored_key(dir.path());
        let authorize = authorize_answers(&local, 200);
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        let selected = zotero.write_service().await.expect("selected");
        assert_eq!(selected.source_label(), "local-api");
        assert!(selected.note().is_none());
        authorize.assert_calls(0);
    }

    #[tokio::test]
    async fn auto_asks_for_a_key_when_none_is_stored() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        local_answers(&local, Some("srv1"));
        let authorize = authorize_answers(&local, 200);
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        assert_eq!(zotero.write_service().await.expect("selected").source_label(), "local-api");
        authorize.assert_calls(1);
    }

    #[tokio::test]
    async fn auto_falls_back_to_the_web_api_when_zotero_quit_since_startup() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        let mut running = local_answers(&local, Some("srv1"));
        stored_key(dir.path());
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        running.delete();
        let selected = zotero.write_service().await.expect("selected");
        assert_eq!(selected.source_label(), "web-api");
        assert!(selected.note().is_some_and(|note| note.contains("did not answer")), "{:?}", selected.note());
    }

    #[tokio::test]
    async fn auto_uses_the_web_api_without_a_local_api_or_write_support() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        // Zotero is not running: the local health check fails at startup.
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        let selected = zotero.write_service().await.expect("selected");
        assert_eq!(selected.source_label(), "web-api");
        assert!(selected.note().is_none(), "nothing to explain without a local API");

        // A read-only Zotero (no server ID, so no local write API): web API, with a note.
        let read_only = httpmock::MockServer::start();
        local_answers(&read_only, None);
        let zotero = driver(&read_only, Some(&web), dir.path(), WriteBackend::Auto).await;
        let selected = zotero.write_service().await.expect("selected");
        assert_eq!(selected.source_label(), "web-api");
        assert!(selected.note().is_some_and(|note| note.contains("no local write API")));

        // A Zotero whose authorization endpoint does not exist: web API as well.
        let no_endpoint = httpmock::MockServer::start();
        local_answers(&no_endpoint, Some("srv1"));
        authorize_answers(&no_endpoint, 404);
        let zotero = driver(&no_endpoint, Some(&web), dir.path(), WriteBackend::Auto).await;
        assert_eq!(zotero.write_service().await.expect("selected").source_label(), "web-api");
    }

    #[tokio::test]
    async fn auto_uses_the_web_api_when_another_zotero_answers() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        let mut first = local_answers(&local, Some("srv1"));
        stored_key(dir.path());
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        first.delete();
        local_answers(&local, Some("srv2"));
        let selected = zotero.write_service().await.expect("selected");
        assert_eq!(selected.source_label(), "web-api");
        assert!(selected.note().is_some_and(|note| note.contains("Zotero-Server-ID changed")));
    }

    #[tokio::test]
    async fn a_denied_authorisation_is_an_error_naming_the_override_not_a_fallback() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        local_answers(&local, Some("srv1"));
        authorize_answers(&local, 403);
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        let error = match zotero.write_service().await {
            Ok(selected) => panic!("selected {}", selected.source_label()),
            Err(error) => error,
        };
        assert!(matches!(error, DriverError::LocalWrites(LocalWriteError::Denied)), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("--write-backend web") && message.contains("write_backend = \"web\""), "{message}");
    }

    #[tokio::test]
    async fn local_never_uses_the_web_api() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Local).await;
        assert!(matches!(zotero.write_service().await, Err(DriverError::LocalWrites(LocalWriteError::NoLocalApi))));
        assert!(matches!(zotero.dry_run_write_service(), Err(DriverError::LocalWrites(LocalWriteError::NoLocalApi))));

        let read_only = httpmock::MockServer::start();
        local_answers(&read_only, None);
        let zotero = driver(&read_only, Some(&web), dir.path(), WriteBackend::Local).await;
        assert!(matches!(zotero.write_service().await, Err(DriverError::LocalWrites(LocalWriteError::NoWriteApi))));
    }

    #[tokio::test]
    async fn web_never_uses_the_local_api() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        local_answers(&local, Some("srv1"));
        stored_key(dir.path());
        let authorize = authorize_answers(&local, 200);
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Web).await;
        assert_eq!(zotero.write_service().await.expect("selected").source_label(), "web-api");
        assert_eq!(zotero.dry_run_write_service().expect("selected").source_label(), "web-api");
        authorize.assert_calls(0);

        let without_web = driver(&local, None, dir.path(), WriteBackend::Web).await;
        let error = without_web.write_service().await.err().expect("no web API");
        assert!(matches!(&error, DriverError::NoWriteBackend(message) if message.contains("--write-backend web")));
    }

    #[tokio::test]
    async fn a_dry_run_names_the_backend_without_asking_zotero() {
        let (local, web, dir) =
            (httpmock::MockServer::start(), httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        local_answers(&local, Some("srv1"));
        let authorize = authorize_answers(&local, 200);
        let zotero = driver(&local, Some(&web), dir.path(), WriteBackend::Auto).await;
        let selected = zotero.dry_run_write_service().expect("selected");
        assert_eq!(selected.source_label(), "local-api");
        let options = crate::zotero::contracts::WriteOptions {
            dry_run: true,
            ..Default::default()
        };
        let operations = [crate::zotero::contracts::ItemOperation::TrashItem {
            item_key: "ABCD2345".into(),
            expected_version: 1,
        }];
        let outcomes = selected.execute_item_operations(&operations, &options).await;
        assert_eq!(outcomes[0].status, crate::zotero::contracts::WriteOutcomeStatus::Success);
        authorize.assert_calls(0);
    }

    #[tokio::test]
    async fn without_any_backend_the_error_says_why() {
        let (local, dir) = (httpmock::MockServer::start(), tempfile::tempdir().expect("dir"));
        let zotero = driver(&local, None, dir.path(), WriteBackend::Auto).await;
        let error = zotero.write_service().await.err().expect("no backend");
        assert!(matches!(&error, DriverError::NoWriteBackend(message) if message.contains("local API cannot take")));
    }
}
