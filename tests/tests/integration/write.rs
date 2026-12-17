use laboro::test_support::serde_json;
use laboro::test_support::zotero_web::types;
use laboro::test_support::{
    AttachmentOperation, ClientPolicies, ItemOperation, TransportEnablement, WriteError, WriteOptions,
    WriteOutcomeStatus, ZoteroDriver,
};
use laboro_tests::write_guard::WriteFixtureGuard;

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
    let config = laboro::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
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

/// Builds a `ZoteroDriver` with only the remote (web-API) transport enabled and
/// returns the write service facade for domain-level write tests.
///
/// Remote-only enablement avoids the local-API health check, which is not part
/// of the write test environment (and would be dropped+logged by the driver
/// per its one-shot verification policy).
async fn require_write_service() -> Result<ZoteroDriver, String> {
    require_web_api().await?;
    let config = laboro::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    let enablement = TransportEnablement {
        local: false,
        remote: true,
    };
    ZoteroDriver::new_with_policies(&config, enablement, &ClientPolicies::default())
        .await
        .map_err(|e| format!("Failed to construct Zotero driver for write tests: {e}"))
}

#[tokio::test]
async fn write_integration_web_api_is_available() {
    require_web_api().await.expect("Web API prerequisite check failed");
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_batch_write_operations_apply_multiple_in_one_call() {
    let driver = require_write_service().await.expect("Failed to create write driver");
    let ws = driver.write_service().expect("write service should be available");

    let create = |title: &str| ItemOperation::CreateItem {
        item: serde_json::json!({
            "itemType": "journalArticle",
            "title": title,
            "collections": []
        }),
    };

    let title1 = format!("{}: Batch Item 1", std::process::id());
    let title2 = format!("{}: Batch Item 2", std::process::id());
    let outcomes = ws.execute_item_operations(&[create(&title1), create(&title2)], &WriteOptions::default()).await;

    assert_eq!(outcomes.len(), 2, "Batch of two creates should return two per-operation outcomes");
    assert!(
        outcomes.iter().all(|o| o.status == WriteOutcomeStatus::Success),
        "Both batch creates should succeed: {outcomes:?}"
    );

    let key1 = outcomes[0].target_key.as_deref().expect("first create should carry a key");
    let key2 = outcomes[1].target_key.as_deref().expect("second create should carry a key");
    assert_ne!(key1, key2, "Two distinct creates should yield distinct item keys");

    // Both items must be readable back from the web API.
    let client = common::fixture_client().expect("failed to create fixture client");
    for (key, title) in [(key1, title1.as_str()), (key2, title2.as_str())] {
        let item = client.get_item(key).await.expect("created item should be readable");
        assert_eq!(item.data.title.as_deref(), Some(title), "Created item should carry its title");
    }

    // Cleanup: delete both created items (versioned).
    for key in [key1, key2] {
        if let Ok(item) = client.get_item(key).await {
            let _ = item; // version read handled inside delete_item_versioned
            let _ = client.delete_item_versioned(key).await;
        }
    }
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_conflict_response_has_expected_structure() {
    let driver = require_write_service().await.expect("Failed to create write driver");
    let ws = driver.write_service().expect("write service should be available");
    let client = common::fixture_client().expect("failed to create fixture client");

    // Create an item to establish a real server version.
    let title = format!("{}: Conflict Structure Test", std::process::id());
    let create_outcomes = ws
        .execute_item_operations(
            &[ItemOperation::CreateItem {
                item: serde_json::json!({ "itemType": "journalArticle", "title": title }),
            }],
            &WriteOptions::default(),
        )
        .await;
    let key = create_outcomes[0].target_key.as_deref().expect("create should succeed").to_owned();

    // Mutating with a deliberately stale version must surface a structured
    // conflict outcome (status=Conflict, expected_version carried, retryable).
    let stale_version = 0i64;
    let patch_outcomes = ws
        .execute_item_operations(
            &[ItemOperation::UpdateTags {
                item_key: key.clone(),
                expected_version: stale_version,
                add: Some(vec!["conflict-test".to_string()]),
                remove: None,
                set: None,
            }],
            &WriteOptions::default(),
        )
        .await;

    let outcome = &patch_outcomes[0];
    assert_eq!(
        outcome.status,
        WriteOutcomeStatus::Conflict,
        "Stale-version mutation should yield a Conflict outcome: {outcome:?}"
    );
    let conflict = outcome.conflict.as_ref().expect("conflict outcome should carry conflict detail");
    assert_eq!(conflict.expected_version, stale_version, "Conflict detail should echo the stale expected_version");
    assert!(conflict.retryable, "Version conflicts are retryable with fresh version info");

    // Cleanup best-effort.
    if let Ok(item) = client.get_item(&key).await {
        let _ = item;
        let _ = client.delete_item_versioned(&key).await;
    }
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
async fn write_integration_dry_run_mode_makes_no_actual_writes() {
    let driver = require_write_service().await.expect("Failed to create write driver");
    let ws = driver.write_service().expect("write service should be available");

    let unique_title = format!("{}: Dry Run Should Not Persist", std::process::id());
    let dry_options = WriteOptions {
        dry_run: true,
        ..Default::default()
    };
    let outcomes = ws
        .execute_item_operations(
            &[ItemOperation::CreateItem {
                item: serde_json::json!({ "itemType": "journalArticle", "title": unique_title }),
            }],
            &dry_options,
        )
        .await;

    // A dry-run create reports success but must not produce a real item key or
    // version — validation happened, nothing was persisted server-side.
    assert_eq!(outcomes.len(), 1, "Dry-run batch should still return one outcome");
    let outcome = &outcomes[0];
    assert_eq!(outcome.status, WriteOutcomeStatus::Success, "Dry-run validation should report success: {outcome:?}");
    assert!(outcome.target_key.is_none(), "Dry-run create must not assign a real item key: {outcome:?}");
    assert!(outcome.new_version.is_none(), "Dry-run create must not report a real version: {outcome:?}");
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_envelope_includes_per_operation_results() {
    let driver = require_write_service().await.expect("Failed to create write driver");
    let ws = driver.write_service().expect("write service should be available");
    let client = common::fixture_client().expect("failed to create fixture client");

    // A mixed batch: one create, one stale-version mutation (conflict), one
    // create. The returned envelope must carry one outcome per operation with
    // the correct per-op status, not a single aggregate result.
    let ok_title = format!("{}: Envelope Item A", std::process::id());
    let conflict_key_title = format!("{}: Envelope Item B", std::process::id());
    let stale_version = 0i64;

    let create_a = ItemOperation::CreateItem {
        item: serde_json::json!({ "itemType": "journalArticle", "title": ok_title }),
    };
    let create_b = ItemOperation::CreateItem {
        item: serde_json::json!({ "itemType": "journalArticle", "title": conflict_key_title }),
    };

    // Create B first so we have a real key to mutate with a stale version.
    let b_outcomes = ws.execute_item_operations(std::slice::from_ref(&create_b), &WriteOptions::default()).await;
    let b_key = b_outcomes[0].target_key.as_deref().expect("second create should succeed").to_owned();

    let conflict_op = ItemOperation::UpdateTags {
        item_key: b_key.clone(),
        expected_version: stale_version,
        add: Some(vec!["envelope-tag".to_string()]),
        remove: None,
        set: None,
    };

    let outcomes = ws.execute_item_operations(&[create_a, conflict_op.clone()], &WriteOptions::default()).await;

    assert_eq!(outcomes.len(), 2, "Envelope should carry one result per operation in the batch");
    assert_eq!(outcomes[0].status, WriteOutcomeStatus::Success, "First op (create) should succeed: {outcomes:?}");
    assert_eq!(
        outcomes[1].status,
        WriteOutcomeStatus::Conflict,
        "Second op (stale mutation) should report a per-operation conflict: {outcomes:?}"
    );
    assert!(outcomes[1].conflict.is_some(), "Per-operation conflict outcome should carry conflict detail");

    // Cleanup both created items.
    let created_keys: Vec<String> = outcomes
        .iter()
        .filter(|o| o.status == WriteOutcomeStatus::Success)
        .filter_map(|o| o.target_key.clone())
        .chain(std::iter::once(b_key.clone()))
        .collect();
    for key in created_keys {
        if let Ok(item) = client.get_item(&key).await {
            let _ = item;
            let _ = client.delete_item_versioned(&key).await;
        }
    }
}

#[tokio::test]
#[ignore = "requires running Zotero web API with valid credentials"]
async fn write_integration_attachment_write_workflow() {
    let driver = require_write_service().await.expect("Failed to create write driver");
    let ws = driver.write_service().expect("write service should be available");
    let client = common::fixture_client().expect("failed to create fixture client");

    // Create a parent item to attach the file to.
    let parent_title = format!("{}: Attachment Parent", std::process::id());
    let parent_outcomes = ws
        .execute_item_operations(
            &[ItemOperation::CreateItem {
                item: serde_json::json!({ "itemType": "journalArticle", "title": parent_title }),
            }],
            &WriteOptions::default(),
        )
        .await;
    let parent_key = parent_outcomes[0].target_key.as_deref().expect("parent create should succeed").to_owned();

    // Write a small real file for the attachment upload.
    let file_path = std::env::temp_dir().join(format!("laboro-{}-attachment.txt", std::process::id()));
    std::fs::write(&file_path, b"laboro attachment integration test payload\n").expect("should write temp file");

    let outcomes = ws
        .execute_attachment_operations(
            &[AttachmentOperation::AttachFile {
                parent_item_key: parent_key.clone(),
                file_path: file_path.to_string_lossy().into_owned(),
                title: Some(format!("{} attached", std::process::id())),
            }],
            &WriteOptions::default(),
        )
        .await;

    let outcome = &outcomes[0];
    assert_eq!(
        outcome.status,
        WriteOutcomeStatus::Success,
        "AttachFile should succeed against the live web API: {outcome:?}"
    );
    let attachment_key = outcome.target_key.as_deref().expect("attachment should carry a key");

    // The attachment item must be readable and linked to the parent.
    let attachment = client.get_item(attachment_key).await.expect("attachment item should be readable");
    assert_eq!(
        attachment.data.parent_item.as_deref(),
        Some(parent_key.as_str()),
        "Attachment should be parented to the created item"
    );

    // Cleanup: trash the attachment then the parent (best-effort).
    let _ = std::fs::remove_file(&file_path);
    if let Ok(att) = client.get_item(attachment_key).await {
        let _ = client.delete_item_versioned(attachment_key).await;
        let _ = att;
    }
    if let Ok(parent) = client.get_item(&parent_key).await {
        let _ = client.delete_item_versioned(&parent_key).await;
        let _ = parent;
    }
}

/// Metadata translation end to end against the web API: adds a public DOI (with its open-access
/// PDF, if Zotero's resolver knows one) into the guard's collection, then thins a copy of it and
/// enriches the copy back; the guard trashes everything. Needs the translation server
/// (`TRANSLATOR_URL`, default `http://127.0.0.1:1969`, as `just services-up` runs it).
#[tokio::test]
async fn write_integration_translation_adds_and_enriches_by_identifier() {
    let mut guard = require_write_guard().await.expect("Failed to create write fixture guard");
    let driver = require_write_service().await.expect("Failed to create write driver");
    let translator = std::env::var("TRANSLATOR_URL").unwrap_or_else(|_| "http://127.0.0.1:1969".to_owned());
    let collection = guard.collection_key().expect("guard collection").to_owned();

    let added = laboro::test_support::translation_lookup(
        &driver,
        &translator,
        vec!["10.1109/CVPR.2016.90".to_owned()],
        true,
        vec![collection],
    )
    .await
    .expect("lookup with add");
    let result = &added["results"][0];
    let key = result["key"].as_str().unwrap_or_else(|| panic!("no key: {added}")).to_owned();
    guard.track_item(&key);
    if let Some(pdf) = result["pdf"]["key"].as_str() {
        guard.track_item(pdf);
    }
    assert_eq!(result["status"], "added", "{added} (is the translation server at {translator} running?)");
    assert_eq!(added["source"], "web-api");
    let item = guard.get_item(&key).await.expect("read the added item");
    let data = serde_json::to_value(&item.data).expect("item data");
    assert_eq!(data["DOI"], "10.1109/CVPR.2016.90", "type-specific fields reach the library");

    // A thinned copy: the title and DOI only.
    let thin = guard.create_item("Translation enrich").await.expect("create a thin item");
    let version = guard.get_item(&thin).await.expect("read the thin item").version;
    let patch: types::ItemPatch =
        serde_json::from_value(serde_json::json!({"DOI": "10.1109/CVPR.2016.90"})).expect("patch");
    guard.patch_item(&thin, version, patch).await.expect("give the thin item a DOI");
    let enriched = laboro::test_support::translation_enrich(&driver, &translator, &[&thin], true)
        .await
        .expect("enrich with apply");
    let result = &enriched["results"][0];
    if let Some(pdf) = result["pdf"]["key"].as_str() {
        guard.track_item(pdf);
    }
    assert_eq!(result["status"], "filled", "{enriched}");
    let data = serde_json::to_value(&guard.get_item(&thin).await.expect("read").data).expect("data");
    assert!(data["publicationTitle"].as_str().is_some_and(|title| !title.is_empty()), "{data}");

    guard.cleanup().await.expect("Cleanup should succeed");
}
