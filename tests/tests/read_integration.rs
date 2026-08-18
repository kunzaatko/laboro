//! Read integration tests for ZoteroMCP.
//!
//! These tests validate the local read path against the seeded read collection.
//! They require:
//!
//! 1. A running Zotero instance with the local API enabled.
//! 2. The seeded read fixtures to have been bootstrapped and synced.
//!
//! If either prerequisite is missing, the tests fail clearly with an
//! actionable message directing the contributor to run the bootstrap flow.
//!
//! ## Running
//!
//! Run the full read integration suite:
//!
//! ```sh
//! cargo nextest run -E 'package(zotero-mcp-tests) & test(read_integration)'
//! ```
//!
//! Or via the default test command (includes unit tests):
//!
//! ```sh
//! cargo nextest run --workspace --no-fail-fast
//! ```

use zotero_mcp::test_support::ZoteroConfig;
use zotero_mcp::test_support::parse_library_type;
use zotero_mcp::test_support::zotero_web::Client as WebClient;
use zotero_mcp::test_support::zotero_web::Error as WebError;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp_tests::harness::READ_TEST_COLLECTION_NAME;
use zotero_mcp_tests::harness::READ_TEST_ITEM_TITLES;
use zotero_mcp_tests::support;

/// Checks if the Zotero local API is available.
///
/// Returns `Ok(())` if available, or an error with the bootstrap-missing
/// message if not.
async fn require_local_api() -> Result<(), String> {
    if support::is_local_api_available().await {
        Ok(())
    } else {
        Err(support::BOOTSTRAP_MISSING_MESSAGE.to_string())
    }
}

/// Creates a read service targeting the local API.
///
/// Uses `ZoteroConfig::from_env()` with the local API base URL. The library
/// type and ID default to `users` and `0` (the locally logged-in user).
fn read_client() -> Result<(WebClient, types::ListCollectionsLibraryType, i64), String> {
    let config = ZoteroConfig::from_env();
    let library_type = parse_library_type(&config.library_type).map_err(|e| format!("Invalid library type: {e}"))?;
    let library_id =
        config.library_id.parse::<i64>().map_err(|e| format!("Invalid library ID '{}': {e}", config.library_id))?;
    Ok((WebClient::new(&config.local_base_url), library_type, library_id))
}

/// Parses the configured library type into the generated enum required by a
/// specific operation.
fn configured_library_type<T>() -> Result<T, String>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let config = ZoteroConfig::from_env();
    parse_library_type::<T>(&config.library_type).map_err(|e| format!("Invalid library type: {e}"))
}

/// Finds the seeded read test collection in the local API.
///
/// Returns the collection if found, or an error with the bootstrap-missing
/// message if the collection is not visible (either not bootstrapped or not
/// synced yet).
async fn find_read_test_collection(
    client: &WebClient,
    library_type: types::ListCollectionsLibraryType,
    library_id: i64,
) -> Result<types::Collection, String> {
    let resp = client
        .list_collections()
        .library_type(library_type)
        .library_id(library_id)
        .zotero_api_version(3)
        .send()
        .await
        .map_err(|e| format!("Failed to list collections from local API: {e}"))?
        .into_inner();

    resp.into_iter()
        .find(|c| c.data.name == READ_TEST_COLLECTION_NAME)
        .ok_or_else(|| support::BOOTSTRAP_MISSING_MESSAGE.to_string())
}

/// Ensures the seeded read test collection is visible, returning it.
///
/// This is the common prerequisite for most read integration tests. If the
/// collection is not found, the test fails with the bootstrap-missing message.
async fn require_seeded_collection(
    client: &WebClient,
    library_type: types::ListCollectionsLibraryType,
    library_id: i64,
) -> Result<types::Collection, String> {
    require_local_api().await?;
    find_read_test_collection(client, library_type, library_id).await
}

// --- Tests ---

#[tokio::test]
async fn read_integration_local_api_is_available() {
    // This is the prerequisite check — if the local API is not available,
    // all other read integration tests will also fail. This test provides
    // the clearest failure message.
    require_local_api().await.expect("Local API prerequisite check failed");
}

#[tokio::test]
async fn read_integration_seeded_collection_is_visible() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    // Verify the collection has the expected name.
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
    let resp = client
        .list_collection_items()
        .library_type(list_lt)
        .library_id(library_id)
        .collection_key(collection_key)
        .zotero_api_version(3)
        .send()
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();

    // Verify that all seeded item titles are present.
    let titles: Vec<String> = resp.iter().filter_map(|item| item.data.title.clone()).collect();

    for expected_title in READ_TEST_ITEM_TITLES {
        let found = titles.iter().any(|t| t == expected_title);
        assert!(
            found,
            "Expected seeded item '{expected_title}' not found in collection items. \
             Found titles: {titles:?}"
        );
    }
}

#[tokio::test]
async fn read_integration_search_finds_seeded_items() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    // Ensure fixtures are seeded before searching.
    require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    let list_lt =
        configured_library_type::<types::ListItemsLibraryType>().expect("Failed to parse list-items library type");

    let resp = client
        .list_items()
        .library_type(list_lt)
        .library_id(library_id)
        .q("ZoteroMCP Read Test")
        .zotero_api_version(3)
        .send()
        .await
        .expect("Failed to search items from local API")
        .into_inner();

    // Verify that at least one seeded item is found.
    let found_titles: Vec<String> = resp.iter().filter_map(|item| item.data.title.clone()).collect();

    let any_match = READ_TEST_ITEM_TITLES.iter().any(|expected| found_titles.iter().any(|found| found == expected));

    assert!(
        any_match,
        "Search for 'ZoteroMCP Read Test' should find at least one seeded item. \
         Found titles: {found_titles:?}"
    );
}

#[tokio::test]
async fn read_integration_get_item_by_key() {
    let (client, library_type, library_id) = read_client().expect("Failed to create read client");
    let collection = require_seeded_collection(&client, library_type, library_id)
        .await
        .expect("Seeded read test collection not found via local API");

    // Get items in the collection to find a key to test get_item.
    let collection_key: types::ListCollectionItemsCollectionKey =
        collection.key.as_str().try_into().expect("collection key from API should be valid");
    let list_collection_lt = configured_library_type::<types::ListCollectionItemsLibraryType>()
        .expect("Failed to parse list-collection-items type");
    let items_resp = client
        .list_collection_items()
        .library_type(list_collection_lt)
        .library_id(library_id)
        .collection_key(collection_key)
        .zotero_api_version(3)
        .send()
        .await
        .expect("Failed to list collection items from local API")
        .into_inner();

    let first_item = items_resp.first().expect("Collection should have at least one seeded item");

    // Now retrieve that item by key.
    let get_item_key: types::GetItemItemKey =
        first_item.key.as_str().try_into().expect("item key from API should be valid");
    let get_item_lt =
        configured_library_type::<types::GetItemLibraryType>().expect("Failed to parse get-item library type");
    let resp = client
        .get_item()
        .library_type(get_item_lt)
        .library_id(library_id)
        .item_key(get_item_key)
        .zotero_api_version(3)
        .send()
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

    // List collections — the response headers should include Last-Modified-Version.
    let rv = client
        .list_collections()
        .library_type(library_type)
        .library_id(library_id)
        .zotero_api_version(3)
        .send()
        .await
        .expect("Failed to list collections from local API");

    // The local API should return a Last-Modified-Version header.
    // This is the version context that downstream write flows forward as
    // If-Unmodified-Since-Version (spec requirement: "Read responses SHALL
    // preserve Zotero version context").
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

    // Try to retrieve an item that doesn't exist.
    // Item keys are 8-character alphanumeric strings — use a valid-format key
    // that is extremely unlikely to exist.
    let result = client
        .get_item()
        .library_type(get_item_lt)
        .library_id(library_id)
        .item_key(item_key)
        .zotero_api_version(3)
        .send()
        .await;

    assert!(result.is_err(), "Retrieving a nonexistent item should return an error, not succeed");

    // Verify the error is an API error (404 Not Found).
    let err = result.unwrap_err();
    assert_eq!(err.status().map(|s| s.as_u16()), Some(404), "Nonexistent item should return 404 Not Found");
    assert!(matches!(err, WebError::ErrorResponse(_)), "Expected HTTP error response for nonexistent item: {err:?}");
}

// --- V1 tool contract stubs (Task 5.2) ---
//
// These stubs document the expected integration behavior of the v1 read-side
// MCP tools. They are `#[ignore]` because they require a running Zotero
// instance with seeded fixtures and stable integration infrastructure.
// Implement the bodies when the integration harness is stable.

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_search_with_filters_returns_filtered_results() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_search_items with filters (item type,
    // tag, collection scope) returns only items matching all filter criteria.
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_items_with_include_expansions_returns_expanded_data() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_get_items with include expansions
    // (notes, attachments, tags, relations, fulltext) returns the expanded
    // data bundles in the normalized item structure.
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_collections_with_pagination_returns_cursor_metadata() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_list_collections with pagination returns
    // cursor metadata (next_cursor, total results) for navigating large lists.
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_list_tags_with_pagination_returns_cursor_metadata() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_list_tags with pagination returns cursor
    // metadata (next_cursor, total results) for navigating large tag lists.
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_response_envelope_includes_context_with_library_identity() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that every read tool result envelope includes a
    // context field carrying the active library identity (library_id,
    // library_type) and the backend source (local API).
}

#[tokio::test]
#[ignore = "requires running Zotero instance with seeded fixtures"]
async fn read_integration_get_attachment_content_resolves_target_and_content_mode() {
    // TODO: Implement when integration test infrastructure is stable
    // This test verifies that zotero_get_attachment_content:
    // - Resolves attachment_key target to the correct attachment
    // - Resolves parent_item target with first_attachment/first_pdf selection
    // - Returns metadata, fulltext, or file_reference content based on content.kind
    // - Rejects page_text without valid page range
    // - Returns structured result with context, attachment, warnings, partial_failures
}
