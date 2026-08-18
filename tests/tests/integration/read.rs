use std::sync::Arc;

use zotero_mcp::test_support::parse_library_type;
use zotero_mcp::test_support::zotero_web::Error as WebError;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp::test_support::{Client, RequestClass, ZoteroConfig};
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

fn read_client() -> Result<(Arc<Client>, types::ListCollectionsLibraryType, i64), String> {
    let config = ZoteroConfig::from_env();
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
    let config = ZoteroConfig::from_env();
    parse_library_type::<T>(&config.library_type).map_err(|e| format!("Invalid library type: {e}"))
}

async fn find_read_test_collection(
    client: &Client,
    library_type: types::ListCollectionsLibraryType,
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
        .map_err(|e| format!("Failed to list collections from local API: {e}"))?
        .into_inner();

    resp.into_iter()
        .find(|c| c.data.name == READ_TEST_COLLECTION_NAME)
        .ok_or_else(|| support::BOOTSTRAP_MISSING_MESSAGE.to_string())
}

async fn require_seeded_collection(
    client: &Client,
    library_type: types::ListCollectionsLibraryType,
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
    let list_lt = configured_library_type::<types::ListCollectionItemsLibraryType>()
        .expect("Failed to parse list-collection-items library type");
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

    let list_lt =
        configured_library_type::<types::ListItemsLibraryType>().expect("Failed to parse list-items library type");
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
        .expect("Failed to search items from local API")
        .into_inner();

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
    let list_collection_lt = configured_library_type::<types::ListCollectionItemsLibraryType>()
        .expect("Failed to parse list-collection-items type");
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
    let get_item_lt =
        configured_library_type::<types::GetItemLibraryType>().expect("Failed to parse get-item library type");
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
    let get_item_lt =
        configured_library_type::<types::GetItemLibraryType>().expect("Failed to parse get-item library type");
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
async fn read_integration_search_with_filters_returns_filtered_results() {}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_items_with_include_expansions_returns_expanded_data() {}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_collections_with_pagination_returns_cursor_metadata() {}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_tags_with_pagination_returns_cursor_metadata() {}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_response_envelope_includes_context_with_library_identity() {}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_attachment_content_resolves_target_and_content_mode() {}
