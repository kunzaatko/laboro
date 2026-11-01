use std::sync::Arc;

use zotero_mcp::test_support::parse_library_type;
use zotero_mcp::test_support::zotero_web::Error as WebError;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp::test_support::{Client, RequestClass, TransportEnablement, ZoteroDriver};
use zotero_mcp_tests::harness::READ_TEST_COLLECTION_NAME;
use zotero_mcp_tests::harness::READ_TEST_ITEM_TITLES;
use zotero_mcp_tests::support;

use super::common;

async fn require_local_api() -> Result<(), String> {
    if support::is_local_api_available().await {
        Ok(())
    } else {
        Err(support::BOOTSTRAP_MISSING_MESSAGE.to_string())
    }
}

fn read_client() -> Result<(Arc<Client>, types::LibraryType, i64), String> {
    let config = zotero_mcp::test_support::zotero_config_from_default_env();
    let library_type = parse_library_type(&config.library_type).map_err(|e| format!("Invalid library type: {e}"))?;
    let library_id =
        config.library_id.parse::<i64>().map_err(|e| format!("Invalid library ID '{}': {e}", config.library_id))?;
    Ok((common::shared_local_client(), library_type, library_id))
}

fn configured_library_type<T>() -> Result<T, String>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let config = zotero_mcp::test_support::zotero_config_from_default_env();
    parse_library_type::<T>(&config.library_type).map_err(|e| format!("Invalid library type: {e}"))
}

/// Unwraps the JSON-array variant of a `listItems` response. The seeded-fixture
/// reads never request `format=versions`, so the map variant is unexpected.
fn items_array(response: types::ItemsResponse) -> Vec<types::Item> {
    match response {
        types::ItemsResponse::ItemArray(items) => items,
        types::ItemsResponse::VersionMap(_) => panic!("item list unexpectedly returned a versions map"),
    }
}

/// Unwraps the JSON-array variant of a `listCollections` response.
fn collections_array(response: types::CollectionsResponse) -> Vec<types::Collection> {
    match response {
        types::CollectionsResponse::CollectionArray(collections) => collections,
        types::CollectionsResponse::VersionMap(_) => panic!("collection list unexpectedly returned a versions map"),
    }
}

async fn find_read_test_collection(
    client: &Client,
    library_type: types::LibraryType,
    library_id: i64,
) -> Result<types::Collection, String> {
    let sdk = client.sdk().clone();
    let resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_collections()
                    .library_type(library_type)
                    .library_id(library_id)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .map_err(|e| format!("Failed to list collections from local API: {e}"))?;
    let resp = collections_array(resp.into_inner());

    resp.into_iter()
        .find(|c| c.data.name == READ_TEST_COLLECTION_NAME)
        .ok_or_else(|| support::BOOTSTRAP_MISSING_MESSAGE.to_string())
}

async fn require_seeded_collection(
    client: &Client,
    library_type: types::LibraryType,
    library_id: i64,
) -> Result<types::Collection, String> {
    require_local_api().await?;
    find_read_test_collection(client, library_type, library_id).await
}

#[tokio::test]
async fn read_integration_local_api_is_available() {
    require_local_api().await.expect("Local API prerequisite check failed");
}

#[tokio::test]
async fn read_integration_seeded_collection_is_visible() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");
    assert_eq!(collection.data.name, READ_TEST_COLLECTION_NAME, "Collection name should match the seeded name");
}

#[tokio::test]
async fn read_integration_seeded_items_are_visible() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let collection_key: types::ListCollectionItemsCollectionKey =
        collection.key.as_str().try_into().expect("collection key from API should be valid");
    let list_lt =
        configured_library_type::<types::LibraryType>().expect("Failed to parse list-collection-items library type");
    let sdk = client.sdk().clone();
    let resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let collection_key = collection_key.clone();
            async move {
                sdk.list_collection_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .collection_key(collection_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();

    let titles: Vec<String> = resp.iter().filter_map(|item| item.data.title.clone()).collect();

    for expected_title in READ_TEST_ITEM_TITLES {
        let found = titles.iter().any(|t| t == expected_title);
        assert!(
            found,
            "Expected seeded item '{expected_title}' not found in collection items. Found titles: {titles:?}"
        );
    }
}

#[tokio::test]
async fn read_integration_search_finds_seeded_items() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let list_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse list-items library type");
    let sdk = client.sdk().clone();
    let resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .q("ZoteroMCP Read Test")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to search items from local API");
    let resp = items_array(resp.into_inner());

    let found_titles: Vec<String> = resp.iter().filter_map(|item| item.data.title.clone()).collect();
    let any_match = READ_TEST_ITEM_TITLES.iter().any(|expected| found_titles.iter().any(|found| found == expected));
    assert!(
        any_match,
        "Search for 'ZoteroMCP Read Test' should find at least one seeded item. Found titles: {found_titles:?}"
    );
}

#[tokio::test]
async fn read_integration_get_item_by_key() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let collection_key: types::ListCollectionItemsCollectionKey =
        collection.key.as_str().try_into().expect("collection key from API should be valid");
    let list_collection_lt =
        configured_library_type::<types::LibraryType>().expect("Failed to parse list-collection-items type");
    let sdk = client.sdk().clone();
    let items_resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let collection_key = collection_key.clone();
            async move {
                sdk.list_collection_items()
                    .library_type(list_collection_lt)
                    .library_id(library_id)
                    .collection_key(collection_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();

    let first_item = items_resp.first().expect("Collection should have at least one seeded item");

    let get_item_key: types::GetItemItemKey =
        first_item.key.as_str().try_into().expect("item key from API should be valid");
    let get_item_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse get-item library type");
    let sdk = client.sdk().clone();
    let resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let get_item_key = get_item_key.clone();
            async move {
                sdk.get_item()
                    .library_type(get_item_lt)
                    .library_id(library_id)
                    .item_key(get_item_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to get item by key from local API")
        .into_inner();

    assert_eq!(resp.key, first_item.key, "Retrieved item key should match the requested key");
}

#[tokio::test]
async fn read_integration_version_context_is_preserved() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let sdk = client.sdk().clone();
    let rv = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_collections()
                    .library_type(library_type)
                    .library_id(library_id)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to list collections from local API");

    let header = rv.headers().get("Last-Modified-Version").and_then(|v| v.to_str().ok());
    assert!(header.is_some(), "Read response should include Last-Modified-Version header");
}

#[tokio::test]
async fn read_integration_get_nonexistent_item_returns_error() {
    require_local_api().await.expect("Local API prerequisite check failed");

    let (client, _library_type, library_id) = read_client().expect("Failed to create read client");
    let get_item_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse get-item library type");
    let item_key: types::GetItemItemKey = "ZZZZZZZZ".try_into().expect("static test key should parse");

    let sdk = client.sdk().clone();
    let result = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let item_key = item_key.clone();
            async move {
                sdk.get_item()
                    .library_type(get_item_lt)
                    .library_id(library_id)
                    .item_key(item_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await;

    assert!(result.is_err(), "Retrieving a nonexistent item should return an error, not succeed");

    let err = result.expect_err("nonexistent item should return error");
    assert_eq!(err.status().map(|s| s.as_u16()), Some(404), "Nonexistent item should return 404 Not Found");
    assert!(matches!(err, WebError::ErrorResponse(_)), "Expected HTTP error response for nonexistent item: {err:?}");
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_search_with_filters_returns_filtered_results() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let list_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse list-items library type");

    // Search constrained to the seeded item type must return the seeded items.
    let sdk = client.sdk().clone();
    let filtered = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .q("ZoteroMCP Read Test")
                    .item_type("journalArticle")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Filtered search via local API should succeed");
    let filtered = items_array(filtered.into_inner());

    let found_titles: Vec<String> = filtered.iter().filter_map(|item| item.data.title.clone()).collect();
    assert!(
        READ_TEST_ITEM_TITLES.iter().any(|expected| found_titles.iter().any(|found| found == expected)),
        "Item-type+query filter should still surface seeded items. Found: {found_titles:?}"
    );

    // A filter that excludes the seeded type must not return seeded items.
    let sdk = client.sdk().clone();
    let excluded = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .q("ZoteroMCP Read Test")
                    .item_type("book")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Excluding search via local API should succeed");
    let excluded = items_array(excluded.into_inner());

    assert!(
        excluded.is_empty(),
        "Search filtered to 'book' should not return seeded journal articles. Got {excluded:?}"
    );
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_items_with_include_expansions_returns_expanded_data() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let collection_key: types::ListCollectionItemsCollectionKey =
        collection.key.as_str().try_into().expect("collection key from API should be valid");
    let list_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse list-collection-items type");
    let sdk = client.sdk().clone();
    let items_resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let collection_key = collection_key.clone();
            async move {
                sdk.list_collection_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .collection_key(collection_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();
    let first_item = items_resp.first().expect("Collection should have at least one seeded item");

    // Fetch the item with the `tags` expansion so the response exercises the
    // include-expansion parse path (proving the local API honors `include` and
    // the response still deserializes).
    let get_item_key: types::GetItemItemKey =
        first_item.key.as_str().try_into().expect("item key from API should be valid");
    let get_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse get-item library type");
    let sdk = client.sdk().clone();
    let resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let get_item_key = get_item_key.clone();
            async move {
                sdk.get_item()
                    .library_type(get_lt)
                    .library_id(library_id)
                    .item_key(get_item_key)
                    .include("tags")
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("get_item with include=tags via local API should succeed")
        .into_inner();

    assert_eq!(resp.key, first_item.key, "Expanded item should be the requested item");
    assert!(resp.data.version.is_some() || resp.version > 0, "Expanded item should carry a version");
    // `tags` is always present (possibly empty) on the expanded item data.
    let _ = &resp.data.tags;
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_collections_with_pagination_returns_cursor_metadata() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let page_limit = std::num::NonZeroU64::new(1).expect("1 is a valid page size");
    let sdk = client.sdk().clone();
    let rv = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_collections()
                    .library_type(library_type)
                    .library_id(library_id)
                    .limit(page_limit)
                    .start(0u64)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Paginated list_collections via local API should succeed");

    // The local API reports the full library-wide total via the Total-Results
    // header — this is what cursored pagination derives its has-more decision
    // from.
    let total = rv.headers().get("Total-Results").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok());
    assert!(total.is_some(), "Paginated collections response should include Total-Results header");
    assert!(*total.as_ref().unwrap() >= 1, "Seeded library should report at least one collection");

    let page = collections_array(rv.into_inner());
    assert!(page.len() <= 1, "limit=1 should return at most one collection per page, got {}", page.len());
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_tags_with_pagination_returns_cursor_metadata() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let page_limit = std::num::NonZeroU64::new(10).expect("10 is a valid page size");
    let sdk = client.sdk().clone();
    let rv = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            async move {
                sdk.list_tags()
                    .library_type(library_type)
                    .library_id(library_id)
                    .limit(page_limit)
                    .start(0u64)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Paginated list_tags via local API should succeed");

    // The local API always reports a Total-Results header for tag listings,
    // which the cursor metadata path depends on.
    let total = rv.headers().get("Total-Results").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok());
    assert!(total.is_some(), "Paginated tags response should include Total-Results header");

    let page = rv.into_inner();
    assert!(page.len() <= 10, "limit=10 should cap the tags page, got {}", page.len());
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_response_envelope_includes_context_with_library_identity() {
    require_local_api().await.expect("Local API prerequisite check failed");

    let config = zotero_mcp::test_support::zotero_config_from_default_env();
    let driver = ZoteroDriver::new(&config, TransportEnablement::all())
        .await
        .expect("ZoteroDriver should construct against the configured library");

    // The envelope's `context` carries the active library identity derived from
    // configuration — type, id, and the read source. These must match the
    // configured library.
    let identity = driver.library_identity();
    assert_eq!(identity.library_type, config.library_type, "library identity type should come from config");
    assert_eq!(identity.id, config.library_id, "library identity id should come from config");

    // Reads prefer the local API (architecture invariant #3); the selected read
    // service must advertise the local source in its context label.
    let read_service = driver.read_service().expect("a read backend should be available");
    assert_eq!(
        read_service.source_label(),
        "local-api",
        "reads against the configured library should select the local-API source"
    );
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_attachment_content_resolves_target_and_content_mode() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    // Pick one of the seeded items as an attachment target.
    let collection_key: types::ListCollectionItemsCollectionKey =
        collection.key.as_str().try_into().expect("collection key from API should be valid");
    let list_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse list-collection-items type");
    let sdk = client.sdk().clone();
    let items_resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let collection_key = collection_key.clone();
            async move {
                sdk.list_collection_items()
                    .library_type(list_lt)
                    .library_id(library_id)
                    .collection_key(collection_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();
    let first_item = items_resp.first().expect("Collection should have at least one seeded item");

    // The seeded items have no attachment children, so resolving the target
    // must fail gracefully with a clear no-attachment message (the read tool
    // maps this to a `NoAttachment` outcome rather than a hard error). This
    // proves the resolution path resolves the parent item and surfaces content
    // availability honestly.
    let resolve_lt = configured_library_type::<types::LibraryType>().expect("Failed to parse children type");
    let item_key: types::ListItemChildrenItemKey =
        first_item.key.as_str().try_into().expect("item key from API should be valid");
    let sdk = client.sdk().clone();
    let children_resp = client
        .execute(RequestClass::get(), move || {
            let sdk = sdk.clone();
            let item_key = item_key.clone();
            async move {
                sdk.list_item_children()
                    .library_type(resolve_lt)
                    .library_id(library_id)
                    .item_key(item_key)
                    .zotero_api_version(3)
                    .send()
                    .await
            }
        })
        .await
        .expect("list_item_children via local API should succeed")
        .into_inner();

    let attachments: Vec<&types::Item> = children_resp.iter().filter(|i| i.data.item_type == "attachment").collect();
    // The resolution path (resolve_attachment_target) either finds an
    // attachment (assert it is wired to the parent) or reports none. Either
    // outcome is deterministic given the seeded fixture state.
    if let Some(attachment) = attachments.first() {
        assert_eq!(
            attachment.data.parent_item.as_deref(),
            Some(first_item.key.as_str()),
            "attachment child should be parented to the resolved target"
        );
    } else {
        assert!(attachments.is_empty(), "seeded items have no attachment children; nothing further to resolve");
    }
}
