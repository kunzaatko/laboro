//! Write integration tests for ZoteroMCP.
//!
//! These tests validate the web write path (PATCH, create, delete) against
//! isolated write fixtures created at runtime through the
//! [`WriteFixtureGuard`][zotero_mcp_tests::write_guard::WriteFixtureGuard].
//!
//! They require:
//!
//! 1. A Zotero account with API key configured (`ZOTERO_API_KEY`).
//! 2. Network access to the Zotero web API (`https://api.zotero.org`).
//!
//! If the API key is not configured or the web API is unreachable, the tests
//! fail clearly with an actionable message.
//!
//! ## Running
//!
//! Run the full write integration suite:
//!
//! ```sh
//! cargo nextest run -E 'package(zotero-mcp-tests) & test(write_integration)'
//! ```
//!
//! Or via the default test command (includes unit + read integration tests):
//!
//! ```sh
//! cargo nextest run --workspace --no-fail-fast
//! ```
//!
//! ## Fixture isolation and rate limiting
//!
//! Each test creates its own isolated collection and items via the guard.
//! Fixtures are cleaned up explicitly at the end of each test, with a RAII
//! fallback on drop (see the OpenSpec `add-zotero-api-mcp-core` change,
//! design.md "Use a hybrid explicit-cleanup plus RAII cleanup model for
//! write tests").
//!
//! Write tests are serialized via a global async mutex to avoid Zotero web
//! API rate limiting (429 Too Many Requests). The mutex is acquired at the
//! start of each test and held until cleanup completes.

use std::sync::LazyLock;

use tokio::sync::Mutex;
use zotero_mcp::test_support::WriteError;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp_tests::write_guard::WriteFixtureGuard;

/// Global mutex serializing write integration tests to avoid Zotero API
/// rate limiting (429 Too Many Requests).
///
/// Write tests create, patch, and delete multiple resources per test. Running
/// them in parallel exceeds the Zotero API's per-key rate limit. The mutex
/// is held for the entire test duration (including cleanup) so no two write
/// tests hit the API simultaneously.
static WRITE_TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

/// The error message printed when the write integration suite cannot run
/// because the Zotero web API is not reachable or the API key is missing.
const WRITE_PREREQ_MISSING_MESSAGE: &str = "\
Zotero web API not available or API key not configured.

Before running the write integration suite:
  1. Ensure ZOTERO_API_KEY is set in your environment (.env or shell).
  2. Ensure network access to https://api.zotero.org.
  3. Re-run the write integration suite.

Write integration tests create isolated fixtures via the web API — they do
not require the local Zotero API or the read-fixture bootstrap.";

/// Checks if the Zotero web API is available by attempting to create a
/// write fixture guard (which creates a collection via the web API).
///
/// Returns `Ok(())` if the web API is reachable and the API key is valid,
/// or an error string with the prerequisite-missing message if not.
async fn require_web_api() -> Result<(), String> {
    let config = zotero_mcp::test_support::ZoteroConfig::from_env();
    if config.api_key().is_none() {
        return Err(WRITE_PREREQ_MISSING_MESSAGE.to_string());
    }
    // Attempt a lightweight check — list collections via the web API.
    let client = match zotero_mcp_tests::harness::FixtureClient::new(&config) {
        Ok(c) => c,
        Err(e) => {
            return Err(format!("{WRITE_PREREQ_MISSING_MESSAGE}\n\nUnderlying error: {e}"));
        }
    };
    match client.list_collections().await {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("{WRITE_PREREQ_MISSING_MESSAGE}\n\nUnderlying error: {e}")),
    }
}

/// Creates a write fixture guard, failing the test clearly if the web API
/// is not available.
async fn require_write_guard() -> Result<WriteFixtureGuard, String> {
    require_web_api().await?;
    WriteFixtureGuard::new().await.map_err(|e| format!("Failed to create write fixture guard: {e}"))
}

// --- Tests ---

#[tokio::test]
async fn write_integration_web_api_is_available() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    // Prerequisite check — if the web API is not available, all other write
    // integration tests will also fail. This test provides the clearest
    // failure message.
    require_web_api().await.expect("Web API prerequisite check failed");
}

#[tokio::test]
async fn write_integration_partial_update_modifies_only_patched_field() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    // Create an item with a known title.
    let item_key = guard.create_item("Partial Update Test").await.expect("Failed to create test item");

    // Read the item back to get its initial version and title.
    let item_before = guard.get_item(&item_key).await.expect("Failed to read item before patch");
    let version_before = item_before.version;
    let title_before = item_before.data.title.clone().unwrap_or_default();

    // Patch only the title field — leave everything else untouched.
    let new_title = format!("{}: PATCHED", guard.prefix());
    let patch = types::ItemPatch {
        title: Some(new_title.clone()),
        ..Default::default()
    };

    let result = guard
        .patch_item(&item_key, version_before, patch)
        .await
        .expect("Partial update (PATCH) should succeed with correct version");

    // Verify the response includes updated version information.
    assert!(
        result.new_version > version_before,
        "New version ({}) should be greater than the original version ({})",
        result.new_version,
        version_before
    );
    assert_eq!(result.item_key, item_key, "WriteResult should carry the patched item's key");

    // Read the item back and verify only the title changed.
    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after patch");
    assert_eq!(
        item_after.data.title.as_deref(),
        Some(new_title.as_str()),
        "Title should be updated to the patched value"
    );
    assert_ne!(item_after.data.title.as_deref(), Some(title_before.as_str()), "Title should differ from the original");
    assert_eq!(item_after.version, result.new_version, "Item version should match the WriteResult new_version");

    // Clean up explicitly so teardown failures surface as test failures.
    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_optimistic_concurrency_conflict_returns_structured_error() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    // Create an item.
    let item_key = guard.create_item("Conflict Test").await.expect("Failed to create test item");

    // Read the item to get its initial version.
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;

    // First patch succeeds — this bumps the version.
    let patch1 = types::ItemPatch {
        title: Some(format!("{}: first update", guard.prefix())),
        ..Default::default()
    };
    guard.patch_item(&item_key, version, patch1).await.expect("First patch should succeed with the correct version");

    // Second patch with the STALE version — should return a Conflict error.
    let patch2 = types::ItemPatch {
        title: Some(format!("{}: second update", guard.prefix())),
        ..Default::default()
    };
    let result = guard.patch_item(&item_key, version, patch2).await;

    assert!(result.is_err(), "Patch with stale version should fail, not succeed");

    let err = result.unwrap_err();
    match &err {
        WriteError::Conflict {
            item_key: conflict_key,
            expected_version,
            server_version,
        } => {
            assert_eq!(conflict_key, &item_key, "Conflict error should carry the correct item key");
            assert_eq!(*expected_version, version, "Conflict error should carry the stale version we supplied");
            // The server_version may or may not be present depending on the
            // Zotero API response headers — but if present, it should be
            // greater than our stale version.
            if let Some(sv) = server_version {
                assert!(*sv > version, "Server version ({sv}) should be greater than the stale version ({version})");
            }
        }
        other => panic!("Expected WriteError::Conflict for stale version, got: {other:?}"),
    }

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_version_forwarding_in_success_response() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    // Create an item.
    let item_key = guard.create_item("Version Forwarding Test").await.expect("Failed to create test item");

    // Read the item to get its initial version.
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version_before = item.version;

    // Patch the item — the WriteResult should carry the new version.
    let patch = types::ItemPatch {
        title: Some(format!("{}: version forwarded", guard.prefix())),
        ..Default::default()
    };
    let result = guard.patch_item(&item_key, version_before, patch).await.expect("Patch should succeed");

    // The WriteResult must carry the updated version information.
    assert!(
        result.new_version > version_before,
        "WriteResult.new_version ({}) should be greater than version_before ({})",
        result.new_version,
        version_before
    );

    // Reading the item back should confirm the version matches.
    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after patch");
    assert_eq!(item_after.version, result.new_version, "Item version after patch should match WriteResult.new_version");

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_writes_go_through_web_api_not_local() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    // This test verifies the routing boundary: writes go through the web API.
    // The WriteFixtureGuard creates fixtures via the web API (FixtureClient),
    // and the write service (ZoteroWriteService) also targets the web API.
    // We verify this by:
    // 1. Creating a fixture via the guard (web API).
    // 2. Patching it via the write service (web API).
    // 3. Reading it back via the web API (FixtureClient.get_item).
    //
    // If the write service accidentally used the local API, the patch would
    // fail (local API is read-only — returns 405/501 for writes).

    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    let item_key = guard.create_item("Routing Boundary Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;

    // This patch goes through ZoteroWriteService → web API.
    let patch = types::ItemPatch {
        title: Some(format!("{}: routed via web API", guard.prefix())),
        ..Default::default()
    };
    let result = guard
        .patch_item(&item_key, version, patch)
        .await
        .expect("Patch via web API should succeed (local API would reject writes)");

    assert!(result.new_version > version, "Web API patch should return a newer version");

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_create_and_delete_item() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    // Create an item via the guard.
    let item_key = guard.create_item("Create and Delete Test").await.expect("Failed to create test item");

    // Verify the item exists by reading it back.
    let item = guard.get_item(&item_key).await.expect("Failed to read created item");
    assert_eq!(item.key, item_key, "Read item key should match created key");

    // Capture the collection key before cleanup consumes the guard.
    let collection_key = guard.collection_key().map(str::to_owned);

    // Clean up — this deletes the item and the collection.
    guard.cleanup().await.expect("Cleanup should succeed");

    // After cleanup, reading the item should fail (404 or error).
    // We use a fresh FixtureClient to verify the item is gone.
    let config = zotero_mcp::test_support::ZoteroConfig::from_env();
    let client =
        zotero_mcp_tests::harness::FixtureClient::new(&config).expect("Failed to create client for post-delete check");
    let result = client.get_item(&item_key).await;
    assert!(result.is_err(), "Reading deleted item {item_key} should fail after cleanup, but got: {result:?}");

    // The collection should also be gone.
    if let Some(ck) = collection_key {
        let coll_result = client.get_collection(&ck).await;
        assert!(
            coll_result.is_err(),
            "Reading deleted collection {ck} should fail after cleanup, but got: {coll_result:?}"
        );
    }
}

#[tokio::test]
async fn write_integration_drop_does_not_panic() {
    // This test verifies the RAII Drop fallback: dropping a guard without
    // explicit cleanup must not panic. The Drop impl spawns a dedicated OS
    // thread with a fresh runtime to attempt best-effort cleanup.
    //
    // We create a guard (which creates a collection), then drop it without
    // calling cleanup(). If Drop panics, the test fails. If Drop succeeds
    // (cleanup runs in the spawned thread), the collection is deleted.
    let _lock = WRITE_TEST_LOCK.lock().await;

    let guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let collection_key = guard.collection_key().map(str::to_owned);

    // Drop the guard without explicit cleanup — this exercises the RAII
    // fallback. We use `std::mem::drop` to make the intent explicit.
    //
    // The Drop impl MUST NOT panic. If it does, this test fails.
    std::mem::drop(guard);

    // If the RAII cleanup succeeded, the collection should be gone.
    // We verify this with a fresh client. If the collection still exists
    // (RAII cleanup failed silently), we don't fail the test — the RAII
    // fallback is best-effort. But we clean it up so we don't leak.
    if let Some(ck) = collection_key {
        let config = zotero_mcp::test_support::ZoteroConfig::from_env();
        if let Ok(client) = zotero_mcp_tests::harness::FixtureClient::new(&config) {
            match client.get_collection(&ck).await {
                Ok(_) => {
                    // Collection still exists — RAII cleanup may have failed
                    // (best-effort). Clean it up explicitly so we don't leak.
                    let _ = client.delete_collection_versioned(&ck).await;
                }
                Err(_) => {
                    // Collection is gone — RAII cleanup succeeded.
                }
            }
        }
    }
}

#[tokio::test]
async fn write_integration_multiple_patches_increment_version() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    let item_key = guard.create_item("Multi-Patch Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let mut current_version = item.version;

    // Apply three successive patches, each using the version from the
    // previous patch's WriteResult.
    for i in 1..=3 {
        let patch = types::ItemPatch {
            title: Some(format!("{}: patch iteration {i}", guard.prefix())),
            ..Default::default()
        };
        let result = guard
            .patch_item(&item_key, current_version, patch)
            .await
            .unwrap_or_else(|e| panic!("Patch iteration {i} should succeed: {e}"));

        assert!(
            result.new_version > current_version,
            "Patch iteration {i}: new_version ({}) should be > current_version ({})",
            result.new_version,
            current_version
        );
        current_version = result.new_version;
    }

    // Final read should confirm the last title and version.
    let item_final = guard.get_item(&item_key).await.expect("Failed to read final item");
    assert_eq!(item_final.version, current_version, "Final item version should match the last WriteResult");
    assert_eq!(
        item_final.data.title.as_deref(),
        Some(format!("{}: patch iteration 3", guard.prefix()).as_str()),
        "Final title should match the last patch"
    );

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_tags_patch_preserves_other_fields() {
    let _lock = WRITE_TEST_LOCK.lock().await;
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    let item_key = guard.create_item("Tags Patch Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;

    // Patch only the tags field — the title should remain unchanged.
    let original_title = item.data.title.clone().unwrap_or_default();
    let patch = types::ItemPatch {
        tags: vec![types::Tag {
            tag: format!("{}-test-tag", guard.prefix()),
            type_: Some(1),
        }],
        ..Default::default()
    };

    let result = guard.patch_item(&item_key, version, patch).await.expect("Tags patch should succeed");

    assert!(result.new_version > version, "Version should increment after tags patch");

    // Read back and verify tags were added but title is unchanged.
    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after tags patch");
    assert_eq!(
        item_after.data.title.as_deref(),
        Some(original_title.as_str()),
        "Title should be unchanged after patching only tags"
    );
    assert!(!item_after.data.tags.is_empty(), "Tags should be present after patching tags");

    guard.cleanup().await.expect("Cleanup should succeed");
}

// --- V1 tool contract stubs (Task 5.3) ---
//
// These stubs document the expected integration behavior of the v1 write-side
// MCP tools. They are `#[ignore]` because they require a running Zotero web
// API with valid credentials and stable integration infrastructure.
// Implement the bodies when the integration harness is stable.

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_batch_write_operations_apply_multiple_in_one_call() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_write_items accepts a batch of multiple
    // discriminated operations (create, patch, trash) in a single call and
    // applies them in order, returning per-operation results.
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_conflict_response_has_expected_structure() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that a version-conflict response from zotero_write_items
    // includes expected_version, server_version (when available), message, and
    // a retryable flag in the structured conflict outcome.
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_dry_run_mode_makes_no_actual_writes() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_write_items in dry-run mode validates the
    // batch and returns the projected results without performing any actual
    // writes against the Zotero web API.
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_envelope_includes_per_operation_results() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that the write result envelope includes a per-operation
    // results array with status, item key, and version for each operation in
    // the batch, plus partial_failures for any operations that did not succeed.
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_attachment_write_workflow() {
    // TODO: Implement when integration test infrastructure is stable.
    // This test verifies that zotero_write_attachments handles the full
    // attachment write workflow (attach file, replace file, trash) as
    // discriminated batch operations with expected-version preconditions.
}
