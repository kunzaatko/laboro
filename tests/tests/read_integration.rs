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

use zotero_mcp::test_support::ZoteroApiError;
use zotero_mcp::test_support::ZoteroConfig;
use zotero_mcp::test_support::ZoteroReadService;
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
fn read_service() -> Result<ZoteroReadService, String> {
    let config = ZoteroConfig::from_env();
    ZoteroReadService::new(&config).map_err(|e| format!("Failed to create read service: {e}"))
}

/// Finds the seeded read test collection in the local API.
///
/// Returns the collection if found, or an error with the bootstrap-missing
/// message if the collection is not visible (either not bootstrapped or not
/// synced yet).
async fn find_read_test_collection(service: &ZoteroReadService) -> Result<types::Collection, String> {
    let resp =
        service.list_collections().await.map_err(|e| format!("Failed to list collections from local API: {e}"))?;

    resp.data
        .into_iter()
        .find(|c| c.data.name == READ_TEST_COLLECTION_NAME)
        .ok_or_else(|| support::BOOTSTRAP_MISSING_MESSAGE.to_string())
}

/// Ensures the seeded read test collection is visible, returning it.
///
/// This is the common prerequisite for most read integration tests. If the
/// collection is not found, the test fails with the bootstrap-missing message.
async fn require_seeded_collection(service: &ZoteroReadService) -> Result<types::Collection, String> {
    require_local_api().await?;
    find_read_test_collection(service).await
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
    let service = read_service().expect("Failed to create read service");
    let collection =
        require_seeded_collection(&service).await.expect("Seeded read test collection not found via local API");

    // Verify the collection has the expected name.
    assert_eq!(collection.data.name, READ_TEST_COLLECTION_NAME, "Collection name should match the seeded name");
}

#[tokio::test]
async fn read_integration_seeded_items_are_visible() {
    let service = read_service().expect("Failed to create read service");
    let collection =
        require_seeded_collection(&service).await.expect("Seeded read test collection not found via local API");

    let resp =
        service.get_collection_items(&collection.key).await.expect("Failed to list collection items from local API");

    // Verify that all seeded item titles are present.
    let titles: Vec<String> = resp.data.iter().filter_map(|item| item.data.title.clone()).collect();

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
    let service = read_service().expect("Failed to create read service");
    // Ensure fixtures are seeded before searching.
    require_seeded_collection(&service).await.expect("Seeded read test collection not found via local API");

    let resp = service.search_items("ZoteroMCP Read Test").await.expect("Failed to search items from local API");

    // Verify that at least one seeded item is found.
    let found_titles: Vec<String> = resp.data.iter().filter_map(|item| item.data.title.clone()).collect();

    let any_match = READ_TEST_ITEM_TITLES.iter().any(|expected| found_titles.iter().any(|found| found == expected));

    assert!(
        any_match,
        "Search for 'ZoteroMCP Read Test' should find at least one seeded item. \
         Found titles: {found_titles:?}"
    );
}

#[tokio::test]
async fn read_integration_get_item_by_key() {
    let service = read_service().expect("Failed to create read service");
    let collection =
        require_seeded_collection(&service).await.expect("Seeded read test collection not found via local API");

    // Get items in the collection to find a key to test get_item.
    let items_resp =
        service.get_collection_items(&collection.key).await.expect("Failed to list collection items from local API");

    let first_item = items_resp.data.first().expect("Collection should have at least one seeded item");

    // Now retrieve that item by key.
    let resp = service.get_item(&first_item.key).await.expect("Failed to get item by key from local API");

    assert_eq!(resp.data.key, first_item.key, "Retrieved item key should match the requested key");
}

#[tokio::test]
async fn read_integration_version_context_is_preserved() {
    let service = read_service().expect("Failed to create read service");
    require_seeded_collection(&service).await.expect("Seeded read test collection not found via local API");

    // List collections — the response should include library_version.
    let resp = service.list_collections().await.expect("Failed to list collections from local API");

    // The local API should return a Last-Modified-Version header.
    // This is the version context that downstream write flows forward as
    // If-Unmodified-Since-Version (spec requirement: "Read responses SHALL
    // preserve Zotero version context").
    assert!(
        resp.library_version.is_some(),
        "Read response should include library_version from Last-Modified-Version header"
    );
}

#[tokio::test]
async fn read_integration_get_nonexistent_item_returns_error() {
    require_local_api().await.expect("Local API prerequisite check failed");

    let service = read_service().expect("Failed to create read service");

    // Try to retrieve an item that doesn't exist.
    // Item keys are 8-character alphanumeric strings — use a valid-format key
    // that is extremely unlikely to exist.
    let result = service.get_item("ZZZZZZZZ").await;

    assert!(result.is_err(), "Retrieving a nonexistent item should return an error, not succeed");

    // Verify the error is an API error (404 Not Found).
    let err = result.unwrap_err();
    let inner = err.inner();
    match inner {
        ZoteroApiError::Api {
            status,
            ..
        } => {
            assert_eq!(*status, 404, "Nonexistent item should return 404 Not Found");
        }
        other => panic!("Expected Api error for nonexistent item, got: {other:?}"),
    }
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
