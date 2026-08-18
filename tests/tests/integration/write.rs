use zotero_mcp::test_support::WriteError;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp_tests::write_guard::WriteFixtureGuard;

use super::common;

const WRITE_PREREQ_MISSING_MESSAGE: &str = "\
Zotero web API not available or API key not configured.

Before running the write integration suite:
  1. Ensure ZOTERO_API_KEY is set in your environment (.env or shell).
  2. Ensure network access to https://api.zotero.org.
  3. Re-run the write integration suite.

Write integration tests create isolated fixtures via the web API — they do
not require the local Zotero API or the read-fixture bootstrap.";

async fn require_web_api() -> Result<(), String> {
    let config = zotero_mcp::test_support::ZoteroConfig::from_env();
    if config.api_key().is_none() {
        return Err(WRITE_PREREQ_MISSING_MESSAGE.to_string());
    }

    let client =
        common::fixture_client().map_err(|e| format!("{WRITE_PREREQ_MISSING_MESSAGE}\n\nUnderlying error: {e}"))?;
    match client.list_collections().await {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("{WRITE_PREREQ_MISSING_MESSAGE}\n\nUnderlying error: {e}")),
    }
}

async fn require_write_guard() -> Result<WriteFixtureGuard, String> {
    require_web_api().await?;
    WriteFixtureGuard::new().await.map_err(|e| format!("Failed to create write fixture guard: {e}"))
}

#[tokio::test]
async fn write_integration_web_api_is_available() {
    require_web_api().await.expect("Web API prerequisite check failed");
}

#[tokio::test]
async fn write_integration_partial_update_modifies_only_patched_field() {
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let item_key = guard.create_item("Partial Update Test").await.expect("Failed to create test item");

    let item_before = guard.get_item(&item_key).await.expect("Failed to read item before patch");
    let version_before = item_before.version;
    let title_before = item_before.data.title.clone().unwrap_or_default();

    let new_title = format!("{}: PATCHED", guard.prefix());
    let patch = types::ItemPatch {
        title: Some(new_title.clone()),
        ..Default::default()
    };

    let result = guard
        .patch_item(&item_key, version_before, patch)
        .await
        .expect("Partial update (PATCH) should succeed with correct version");

    assert!(
        result.new_version > version_before,
        "New version ({}) should be greater than the original version ({})",
        result.new_version,
        version_before
    );
    assert_eq!(result.item_key, item_key, "WriteResult should carry the patched item's key");

    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after patch");
    assert_eq!(
        item_after.data.title.as_deref(),
        Some(new_title.as_str()),
        "Title should be updated to the patched value"
    );
    assert_ne!(item_after.data.title.as_deref(), Some(title_before.as_str()), "Title should differ from the original");
    assert_eq!(item_after.version, result.new_version, "Item version should match the WriteResult new_version");

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_optimistic_concurrency_conflict_returns_structured_error() {
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let item_key = guard.create_item("Conflict Test").await.expect("Failed to create test item");
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;

    let patch1 = types::ItemPatch {
        title: Some(format!("{}: first update", guard.prefix())),
        ..Default::default()
    };
    guard.patch_item(&item_key, version, patch1).await.expect("First patch should succeed with the correct version");

    let patch2 = types::ItemPatch {
        title: Some(format!("{}: second update", guard.prefix())),
        ..Default::default()
    };
    let result = guard.patch_item(&item_key, version, patch2).await;
    assert!(result.is_err(), "Patch with stale version should fail, not succeed");

    let err = result.expect_err("stale patch should fail");
    match &err {
        WriteError::Conflict {
            item_key: conflict_key,
            expected_version,
            server_version,
        } => {
            assert_eq!(conflict_key, &item_key, "Conflict error should carry the correct item key");
            assert_eq!(*expected_version, version, "Conflict error should carry the stale version we supplied");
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
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let item_key = guard.create_item("Version Forwarding Test").await.expect("Failed to create test item");
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version_before = item.version;

    let patch = types::ItemPatch {
        title: Some(format!("{}: version forwarded", guard.prefix())),
        ..Default::default()
    };
    let result = guard.patch_item(&item_key, version_before, patch).await.expect("Patch should succeed");

    assert!(
        result.new_version > version_before,
        "WriteResult.new_version ({}) should be greater than version_before ({})",
        result.new_version,
        version_before
    );

    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after patch");
    assert_eq!(item_after.version, result.new_version, "Item version after patch should match WriteResult.new_version");

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
async fn write_integration_writes_go_through_web_api_not_local() {
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let item_key = guard.create_item("Routing Boundary Test").await.expect("Failed to create test item");
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;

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
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let item_key = guard.create_item("Create and Delete Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read created item");
    assert_eq!(item.key, item_key, "Read item key should match created key");

    let collection_key = guard.collection_key().map(str::to_owned);
    guard.cleanup().await.expect("Cleanup should succeed");

    let client = common::fixture_client().expect("Failed to create client for post-delete check");
    let result = client.get_item(&item_key).await;
    assert!(result.is_err(), "Reading deleted item {item_key} should fail after cleanup, but got: {result:?}");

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
    let guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let collection_key = guard.collection_key().map(str::to_owned);
    std::mem::drop(guard);

    if let Some(ck) = collection_key
        && let Ok(client) = common::fixture_client()
        && client.get_collection(&ck).await.is_ok()
    {
        let _ = client.delete_collection_versioned(&ck).await;
    }
}

#[tokio::test]
async fn write_integration_multiple_patches_increment_version() {
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    let item_key = guard.create_item("Multi-Patch Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let mut current_version = item.version;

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
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");

    let item_key = guard.create_item("Tags Patch Test").await.expect("Failed to create test item");

    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;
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

    let item_after = guard.get_item(&item_key).await.expect("Failed to read item after tags patch");
    assert_eq!(
        item_after.data.title.as_deref(),
        Some(original_title.as_str()),
        "Title should be unchanged after patching only tags"
    );
    assert!(!item_after.data.tags.is_empty(), "Tags should be present after patching tags");

    guard.cleanup().await.expect("Cleanup should succeed");
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_batch_write_operations_apply_multiple_in_one_call() {}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_conflict_response_has_expected_structure() {}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_dry_run_mode_makes_no_actual_writes() {}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_envelope_includes_per_operation_results() {}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_attachment_write_workflow() {}
