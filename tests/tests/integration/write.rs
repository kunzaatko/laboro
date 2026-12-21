//! Live write tests (`local-first-writes` D6).
//!
//! Every test body runs against a [`Backend`]. The `<test>::local_write_integration` tests write through
//! the local API of the running Zotero (the test profile) and run in the `default` nextest profile:
//! no rate limits. They need a stored local key for the running Zotero's server ID and are skipped,
//! with a message naming `laboro zotero authorize`, without one; they never show Zotero's
//! authorization prompt and never touch the web API. The `<test>::web_write_integration` subset (create,
//! patch, conflict, upload, trash) writes through the Zotero web API and runs only in `gate`.

use laboro::test_support::serde_json;
use laboro::test_support::zotero_web::types;
use laboro::test_support::{
    AttachmentOperation, ClientPolicies, ItemOperation, TransportEnablement, WriteError, WriteOptions,
    WriteOutcomeStatus, ZoteroDriver,
};
use laboro_tests::harness::FixtureClient;
use laboro_tests::write_guard::WriteFixtureGuard;

use super::common;

const WRITE_PREREQ_MISSING_MESSAGE: &str = "\
Zotero web API not available or API key not configured.

Before running the web write integration suite:
  1. Ensure ZOTERO_API_KEY is set in your environment (.env or shell).
  2. Ensure network access to https://api.zotero.org.
  3. Re-run the web write integration suite.

Web write integration tests create isolated fixtures via the web API — they do
not require the local Zotero API or the read-fixture bootstrap.";

/// The API a test writes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    /// The local API of the running Zotero (test profile).
    Local,
    /// The Zotero web API.
    Web,
}

/// The driver a test writes through and the fixture client of the same API (so versions agree).
struct Setup {
    driver: ZoteroDriver,
    client: FixtureClient,
    backend: Backend,
}

impl Setup {
    /// A fixture guard (an isolated collection) on the backend under test.
    async fn guard(&self) -> WriteFixtureGuard {
        WriteFixtureGuard::with_client(self.client.clone()).await.expect("Failed to create write fixture guard")
    }

    /// The `context.source` of the backend under test.
    fn source(&self) -> &'static str {
        match self.backend {
            Backend::Local => "local-api",
            Backend::Web => "web-api",
        }
    }
}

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

/// The driver and fixture client of `backend`. `None` skips a local test (the reason goes to
/// stderr); a missing web API fails a web test.
async fn setup(backend: Backend) -> Option<Setup> {
    match backend {
        Backend::Local => match laboro::test_support::local_write_access().await {
            Ok(access) => {
                let client = FixtureClient::local(&access).expect("local fixture client");
                Some(Setup {
                    driver: access.driver,
                    client,
                    backend,
                })
            }
            Err(reason) => {
                eprintln!("SKIPPED: the local write tests need a stored local API key: {reason}");
                None
            }
        },
        Backend::Web => {
            require_web_api().await.expect("Web API prerequisite check failed");
            let config = laboro::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
            // Remote only: the web subset must not depend on (or write to) the local API.
            let enablement = TransportEnablement {
                local: false,
                remote: true,
            };
            let driver = ZoteroDriver::new_with_policies(&config, enablement, &ClientPolicies::default())
                .await
                .expect("Failed to construct Zotero driver for write tests");
            Some(Setup {
                driver,
                client: common::fixture_client().expect("failed to create fixture client"),
                backend,
            })
        }
    }
}

/// Runs a test body against the local API (`<body>::local_write_integration`, default profile)
/// and, when listed, the web API (`<body>::web_write_integration`, gate only). The module shares the
/// body's name (modules and functions live in different namespaces).
macro_rules! write_test {
    ($body:ident, $($prefix:ident => $backend:ident),+) => {
        mod $body {
            $(
                #[tokio::test]
                async fn $prefix() {
                    if let Some(setup) = super::setup(super::Backend::$backend).await {
                        super::$body(setup).await;
                    }
                }
            )+
        }
    };
}

#[tokio::test]
async fn web_write_integration_web_api_is_available() {
    require_web_api().await.expect("Web API prerequisite check failed");
}

async fn batch_write_operations_apply_multiple_in_one_call(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service should be available");
    assert_eq!(ws.source_label(), setup.source());

    let create = |title: String| ItemOperation::CreateItem {
        item: serde_json::json!({
            "itemType": "journalArticle",
            "title": title,
            "collections": [guard.collection_key()]
        }),
    };
    let title1 = format!("{}: Batch Item 1", guard.prefix());
    let title2 = format!("{}: Batch Item 2", guard.prefix());
    let outcomes =
        ws.execute_item_operations(&[create(title1.clone()), create(title2.clone())], &WriteOptions::default()).await;

    assert_eq!(outcomes.len(), 2, "Batch of two creates should return two per-operation outcomes");
    assert!(
        outcomes.iter().all(|o| o.status == WriteOutcomeStatus::Success),
        "Both batch creates should succeed: {outcomes:?}"
    );
    let key1 = outcomes[0].target_key.clone().expect("first create should carry a key");
    let key2 = outcomes[1].target_key.clone().expect("second create should carry a key");
    guard.track_item(&key1);
    guard.track_item(&key2);
    assert_ne!(key1, key2, "Two distinct creates should yield distinct item keys");

    for (key, title) in [(&key1, &title1), (&key2, &title2)] {
        let item = guard.get_item(key).await.expect("created item should be readable");
        assert_eq!(item.data.title.as_deref(), Some(title.as_str()), "Created item should carry its title");
    }
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(batch_write_operations_apply_multiple_in_one_call, local_write_integration => Local);

async fn conflict_response_has_expected_structure(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service should be available");
    let key = guard.create_item("Conflict Structure Test").await.expect("Failed to create test item");
    let version = guard.get_item(&key).await.expect("read").version;
    // Move the item past the version the stale mutation names.
    let patch = types::ItemPatch {
        title: Some(format!("{}: moved on", guard.prefix())),
        ..Default::default()
    };
    guard.patch_item(&key, version, patch).await.expect("first patch");

    // Mutating with a stale version must surface a structured conflict outcome
    // (status=Conflict, expected_version carried, retryable).
    let patch_outcomes = ws
        .execute_item_operations(
            &[ItemOperation::UpdateTags {
                item_key: key.clone(),
                expected_version: version,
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
    assert_eq!(conflict.expected_version, version, "Conflict detail should echo the stale expected_version");
    assert!(conflict.retryable, "Version conflicts are retryable with fresh version info");
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(conflict_response_has_expected_structure, local_write_integration => Local);

async fn partial_update_modifies_only_patched_field(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Partial Update Test").await.expect("Failed to create test item");

    let item_before = guard.get_item(&item_key).await.expect("Failed to read item before patch");
    let version_before = item_before.version;
    let title_before = item_before.data.title.clone().unwrap_or_default();

    let new_title = format!("{}: PATCHED", guard.prefix());
    let patch = types::ItemPatch {
        title: Some(new_title.clone()),
        ..Default::default()
    };
    let ws = setup.driver.write_service().await.expect("write service");
    let result = ws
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
write_test!(partial_update_modifies_only_patched_field, local_write_integration => Local, web_write_integration => Web);

async fn optimistic_concurrency_conflict_returns_structured_error(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Conflict Test").await.expect("Failed to create test item");
    let version = guard.get_item(&item_key).await.expect("Failed to read item").version;
    let ws = setup.driver.write_service().await.expect("write service");

    let patch1 = types::ItemPatch {
        title: Some(format!("{}: first update", guard.prefix())),
        ..Default::default()
    };
    ws.patch_item(&item_key, version, patch1).await.expect("First patch should succeed with the correct version");

    let patch2 = types::ItemPatch {
        title: Some(format!("{}: second update", guard.prefix())),
        ..Default::default()
    };
    let err = ws.patch_item(&item_key, version, patch2).await.expect_err("Patch with stale version should fail");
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
write_test!(optimistic_concurrency_conflict_returns_structured_error, local_write_integration => Local, web_write_integration => Web);

async fn version_forwarding_in_success_response(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Version Forwarding Test").await.expect("Failed to create test item");
    let version_before = guard.get_item(&item_key).await.expect("Failed to read item").version;

    let patch = types::ItemPatch {
        title: Some(format!("{}: version forwarded", guard.prefix())),
        ..Default::default()
    };
    let ws = setup.driver.write_service().await.expect("write service");
    let result = ws.patch_item(&item_key, version_before, patch).await.expect("Patch should succeed");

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
write_test!(version_forwarding_in_success_response, local_write_integration => Local);

async fn writes_go_through_the_selected_backend(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Routing Boundary Test").await.expect("Failed to create test item");
    let version = guard.get_item(&item_key).await.expect("Failed to read item").version;

    let ws = setup.driver.write_service().await.expect("write service");
    assert_eq!(ws.source_label(), setup.source(), "the write goes to the backend the test selected");
    let patch = types::ItemPatch {
        title: Some(format!("{}: routed via {}", guard.prefix(), setup.source())),
        ..Default::default()
    };
    let result = ws.patch_item(&item_key, version, patch).await.expect("Patch should succeed");
    assert!(result.new_version > version, "The patch should return a newer version");
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(writes_go_through_the_selected_backend, local_write_integration => Local);

async fn create_and_trash_item(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service");
    let created = ws
        .execute_item_operations(
            &[ItemOperation::CreateItem {
                item: serde_json::json!({
                    "itemType": "journalArticle",
                    "title": format!("{}: Create and Trash Test", guard.prefix()),
                    "collections": [guard.collection_key()]
                }),
            }],
            &WriteOptions::default(),
        )
        .await;
    assert_eq!(created[0].status, WriteOutcomeStatus::Success, "create should succeed: {created:?}");
    let item_key = created[0].target_key.clone().expect("the create carries a key");
    // The guard deletes the trashed item permanently at cleanup.
    guard.track_item(&item_key);

    let item = guard.get_item(&item_key).await.expect("Failed to read created item");
    assert!(!is_trashed(&item.data.deleted), "a new item is not in the trash");

    let stale = ws
        .execute_item_operations(
            &[ItemOperation::TrashItem {
                item_key: item_key.clone(),
                expected_version: item.version - 1,
            }],
            &WriteOptions::default(),
        )
        .await;
    assert_eq!(stale[0].status, WriteOutcomeStatus::Conflict, "a stale version must conflict: {stale:?}");

    let outcomes = ws
        .execute_item_operations(
            &[ItemOperation::TrashItem {
                item_key: item_key.clone(),
                expected_version: item.version,
            }],
            &WriteOptions::default(),
        )
        .await;
    assert_eq!(outcomes[0].status, WriteOutcomeStatus::Success, "trash should succeed: {outcomes:?}");

    // Trashed, not deleted: the item is still readable, flagged as deleted, with a newer version.
    let trashed = guard.get_item(&item_key).await.expect("a trashed item is still readable");
    assert!(is_trashed(&trashed.data.deleted), "the item is in the trash: {:?}", trashed.data.deleted);
    assert!(trashed.version > item.version, "trashing bumps the version");

    guard.cleanup().await.expect("Cleanup should succeed");
}

fn is_trashed(flag: &Option<types::ReadTrashFlag>) -> bool {
    matches!(flag, Some(types::ReadTrashFlag::Boolean(true) | types::ReadTrashFlag::Integer(1)))
}
write_test!(create_and_trash_item, local_write_integration => Local, web_write_integration => Web);

async fn drop_does_not_panic(setup: Setup) {
    let guard = setup.guard().await;
    let collection_key = guard.collection_key().map(str::to_owned);
    std::mem::drop(guard);

    if let Some(ck) = collection_key
        && setup.client.get_collection(&ck).await.is_ok()
    {
        let _ = setup.client.delete_collection_versioned(&ck).await;
    }
}
write_test!(drop_does_not_panic, local_write_integration => Local);

async fn multiple_patches_increment_version(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Multi-Patch Test").await.expect("Failed to create test item");
    let mut current_version = guard.get_item(&item_key).await.expect("Failed to read item").version;
    let ws = setup.driver.write_service().await.expect("write service");

    for i in 1..=3 {
        let patch = types::ItemPatch {
            title: Some(format!("{}: patch iteration {i}", guard.prefix())),
            ..Default::default()
        };
        let result = ws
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
write_test!(multiple_patches_increment_version, local_write_integration => Local);

async fn tags_patch_preserves_other_fields(setup: Setup) {
    let mut guard = setup.guard().await;
    let item_key = guard.create_item("Tags Patch Test").await.expect("Failed to create test item");
    let item = guard.get_item(&item_key).await.expect("Failed to read item");
    let version = item.version;
    let original_title = item.data.title.clone().unwrap_or_default();
    let patch = types::ItemPatch {
        tags: Some(vec![types::Tag {
            tag: format!("{}-test-tag", guard.prefix()),
            type_: Some(1),
        }]),
        ..Default::default()
    };
    let ws = setup.driver.write_service().await.expect("write service");
    let result = ws.patch_item(&item_key, version, patch).await.expect("Tags patch should succeed");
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
write_test!(tags_patch_preserves_other_fields, local_write_integration => Local);

async fn dry_run_mode_makes_no_actual_writes(setup: Setup) {
    let ws = setup.driver.dry_run_write_service().expect("dry-run write service");
    assert_eq!(ws.source_label(), setup.source());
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

    // A dry-run create reports success but must not produce a real item key or version.
    assert_eq!(outcomes.len(), 1, "Dry-run batch should still return one outcome");
    let outcome = &outcomes[0];
    assert_eq!(outcome.status, WriteOutcomeStatus::Success, "Dry-run validation should report success: {outcome:?}");
    assert!(outcome.target_key.is_none(), "Dry-run create must not assign a real item key: {outcome:?}");
    assert!(outcome.new_version.is_none(), "Dry-run create must not report a real version: {outcome:?}");
}
write_test!(dry_run_mode_makes_no_actual_writes, local_write_integration => Local);

async fn envelope_includes_per_operation_results(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service");
    let collection = guard.collection_key().map(str::to_owned);

    // A mixed batch: one create and one stale-version mutation (conflict). One outcome per
    // operation with the correct per-op status, not a single aggregate result.
    let b_key = guard.create_item("Envelope Item B").await.expect("create B");
    let b_version = guard.get_item(&b_key).await.expect("read B").version;
    let patch = types::ItemPatch {
        title: Some(format!("{}: Envelope Item B moved on", guard.prefix())),
        ..Default::default()
    };
    guard.patch_item(&b_key, b_version, patch).await.expect("move B on");

    let create_a = ItemOperation::CreateItem {
        item: serde_json::json!({
            "itemType": "journalArticle",
            "title": format!("{}: Envelope Item A", guard.prefix()),
            "collections": [collection]
        }),
    };
    let conflict_op = ItemOperation::UpdateTags {
        item_key: b_key.clone(),
        expected_version: b_version,
        add: Some(vec!["envelope-tag".to_string()]),
        remove: None,
        set: None,
    };
    let outcomes = ws.execute_item_operations(&[create_a, conflict_op], &WriteOptions::default()).await;
    if let Some(key) = outcomes[0].target_key.as_deref() {
        guard.track_item(key);
    }

    assert_eq!(outcomes.len(), 2, "Envelope should carry one result per operation in the batch");
    assert_eq!(outcomes[0].status, WriteOutcomeStatus::Success, "First op (create) should succeed: {outcomes:?}");
    assert_eq!(
        outcomes[1].status,
        WriteOutcomeStatus::Conflict,
        "Second op (stale mutation) should report a per-operation conflict: {outcomes:?}"
    );
    assert!(outcomes[1].conflict.is_some(), "Per-operation conflict outcome should carry conflict detail");
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(envelope_includes_per_operation_results, local_write_integration => Local);

async fn attachment_write_workflow(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service");
    let parent_key = guard.create_item("Attachment Parent").await.expect("create the parent");

    // A small real file for the attachment upload.
    let file_path =
        std::env::temp_dir().join(format!("laboro-{}-{}-attachment.txt", std::process::id(), setup.source()));
    std::fs::write(&file_path, b"laboro attachment integration test payload\n").expect("should write temp file");

    let outcomes = ws
        .execute_attachment_operations(
            &[AttachmentOperation::AttachFile {
                parent_item_key: parent_key.clone(),
                file_path: file_path.to_string_lossy().into_owned(),
                title: Some(format!("{} attached", guard.prefix())),
            }],
            &WriteOptions::default(),
        )
        .await;
    let _ = std::fs::remove_file(&file_path);

    let outcome = &outcomes[0];
    assert_eq!(outcome.status, WriteOutcomeStatus::Success, "AttachFile should succeed: {outcome:?}");
    let attachment_key = outcome.target_key.clone().expect("attachment should carry a key");
    // Children are deleted before their parent.
    guard.track_item(&attachment_key);

    let attachment = guard.get_item(&attachment_key).await.expect("attachment item should be readable");
    assert_eq!(
        attachment.data.parent_item.as_deref(),
        Some(parent_key.as_str()),
        "Attachment should be parented to the created item"
    );
    let file_name = file_path.file_name().and_then(|name| name.to_str()).expect("file name");
    assert_eq!(attachment.data.filename.as_deref(), Some(file_name), "Attachment should carry the file name");
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(attachment_write_workflow, local_write_integration => Local, web_write_integration => Web);

/// Metadata translation end to end: adds a public DOI (with its open-access PDF, if Zotero's
/// resolver knows one) into the guard's collection, then thins a copy of it and enriches the copy
/// back; the guard trashes everything. Needs the translation server (`TRANSLATOR_URL`, default
/// `http://127.0.0.1:1969`, as `just services-up` runs it); skipped without it.
async fn translation_adds_and_enriches_by_identifier(setup: Setup) {
    let translator = std::env::var("TRANSLATOR_URL").unwrap_or_else(|_| "http://127.0.0.1:1969".to_owned());
    if reqwest::Client::new().get(&translator).send().await.is_err() {
        eprintln!("SKIPPED: no translation server answers at {translator} (`just services-up` runs one)");
        return;
    }
    let mut guard = setup.guard().await;
    let collection = guard.collection_key().expect("guard collection").to_owned();

    let added = laboro::test_support::translation_lookup(
        &setup.driver,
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
    assert_eq!(result["status"], "added", "{added}");
    assert_eq!(added["source"], setup.source());
    let item = guard.get_item(&key).await.expect("read the added item");
    let data = serde_json::to_value(&item.data).expect("item data");
    assert_eq!(data["DOI"], "10.1109/CVPR.2016.90", "type-specific fields reach the library");

    // A thinned copy: the title and DOI only.
    let thin = guard.create_item("Translation enrich").await.expect("create a thin item");
    let version = guard.get_item(&thin).await.expect("read the thin item").version;
    let patch: types::ItemPatch =
        serde_json::from_value(serde_json::json!({"DOI": "10.1109/CVPR.2016.90"})).expect("patch");
    guard.patch_item(&thin, version, patch).await.expect("give the thin item a DOI");
    let enriched = laboro::test_support::translation_enrich(&setup.driver, &translator, &[&thin], true)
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
write_test!(translation_adds_and_enriches_by_identifier, local_write_integration => Local);

async fn items_are_selected_by_citation_key(setup: Setup) {
    let mut guard = setup.guard().await;
    let ws = setup.driver.write_service().await.expect("write service");
    // Unique per run: the fixture collection's key.
    let citation_key = format!("laboroTest{}", guard.collection_key().expect("fixture collection"));
    let create = |title: &str, citation_key: String| ItemOperation::CreateItem {
        item: serde_json::json!({
            "itemType": "journalArticle",
            "title": format!("{}: {title}", guard.prefix()),
            "citationKey": citation_key,
            "collections": [guard.collection_key()]
        }),
    };
    let outcomes = ws
        .execute_item_operations(
            &[create("Cited", citation_key.clone()), create("Longer citation key", format!("{citation_key}b"))],
            &WriteOptions::default(),
        )
        .await;
    let keys: Vec<String> = outcomes
        .iter()
        .map(|outcome| outcome.target_key.clone().unwrap_or_else(|| panic!("create failed: {outcome:?}")))
        .collect();
    for key in &keys {
        guard.track_item(key);
    }

    let listed = laboro::test_support::list_items(&setup.driver, std::slice::from_ref(&citation_key))
        .await
        .expect("the citation key selects an item");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["key"], keys[0].as_str());
    assert_eq!(listed[0]["citationKey"], citation_key.as_str());
    guard.cleanup().await.expect("Cleanup should succeed");
}
write_test!(items_are_selected_by_citation_key, local_write_integration => Local);
