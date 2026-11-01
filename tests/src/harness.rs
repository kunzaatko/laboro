//! Integration test harness for ZoteroMCP.
//!
//! This module provides fixture lifecycle management, test-environment helpers,
//! and shared orchestration used by both read and write integration test suites.
//!
//! ## Read Fixture Lifecycle
//!
//! Read integration tests use a **seeded read collection** that is prepared
//! ahead of the test run by the `zotero-mcp-test-helper` binary (see
//! `src/bin/test_helper.rs`). The lifecycle is:
//!
//! 1. **Bootstrap** (`read-tests-bootstrap`): creates or refreshes the seeded
//!    read collection and items via the Zotero **web API** (writes go through
//!    the web API per architecture invariant #3).
//! 2. **Sync**: the user syncs Zotero so the fixtures become visible through
//!    the **local API** (reads use the local API).
//! 3. **Run tests**: the read integration suite validates the local read path
//!    against the seeded collection.
//! 4. **Cleanup** (`read-tests-cleanup`): removes the seeded read collection
//!    and associated items via the web API.
//!
//! The sync boundary is explicit — the helper binary prints a reminder after
//! bootstrap. This is a design decision (see the OpenSpec `add-zotero-api-mcp-core`
//! change, design.md "Manage read fixtures through a logged helper binary with
//! an explicit sync boundary").
//!
//! ## Write Fixture Lifecycle
//!
//! Write integration tests use a [`WriteFixtureGuard`] that creates isolated
//! test collections and items at runtime through the web API. The guard owns
//! the cleanup contract: explicit async cleanup surfaces teardown failures as
//! test failures, and a `Drop` impl performs best-effort cleanup as a
//! panic-safety fallback. See the design.md decision "Use a hybrid
//! explicit-cleanup plus RAII cleanup model for write tests".

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use zotero_mcp::test_support::parse_library_type;
use zotero_mcp::test_support::zotero_web::types;
use zotero_mcp::test_support::{Client, RequestClass, Source, WriteError, WriteResult, ZoteroConfig, remote_policy};

/// Name of the seeded read test collection.
///
/// This name is used to find or create the collection during bootstrap and to
/// locate it during cleanup. It is deterministic so the bootstrap is idempotent.
pub const READ_TEST_COLLECTION_NAME: &str = "ZoteroMCP Read Test Collection";

/// Titles of the seeded read test items.
///
/// These are deterministic so tests can assert on their presence. The titles
/// are chosen to be searchable via the Zotero `q` parameter.
pub const READ_TEST_ITEM_TITLES: &[&str] = &[
    "ZoteroMCP Read Test: Semantic Search Foundations",
    "ZoteroMCP Read Test: Local API Routing Boundary",
    "ZoteroMCP Read Test: Optimistic Concurrency Patterns",
];

static SHARED_REMOTE_GATEWAY: AtomicUsize = AtomicUsize::new(0);
static SHARED_REMOTE_CLIENT: OnceLock<Arc<Client>> = OnceLock::new();

/// Number of times callers have resolved the shared remote gateway (an
/// observability counter: 0 before first use, >=1 after init, rising with each
/// reuse). Lets tests deterministically prove all callers route through one
/// shared instance without relying on cross-test log capture.
pub fn shared_remote_gateway_uses() -> usize {
    SHARED_REMOTE_GATEWAY.load(Ordering::SeqCst)
}

/// Returns the process-wide shared remote gateway `Client`.
///
/// This is the SINGLE `Client` instance all write/remote integration callers
/// route through, so the gateway's rate limiter, retry policy, and
/// `Backoff`/`Retry-After` pause gates are genuinely shared. `tracing::trace!`
/// on every access + the Arc strong-count let a run verify (via logs or a
/// `tracing-test` capture) that reuse is happening on one instance.
fn shared_remote_gateway(config: &ZoteroConfig) -> Arc<Client> {
    let client = SHARED_REMOTE_CLIENT
        .get_or_init(|| {
            tracing::debug!("shared remote gateway initialized once (process-wide single client)");
            Arc::new(Client::new(Source::Remote, &config.web_base_url, &remote_policy()))
        })
        .clone();
    let uses = SHARED_REMOTE_GATEWAY.fetch_add(1, Ordering::SeqCst) + 1;
    tracing::trace!(uses, strong_count = Arc::strong_count(&client), "shared remote gateway reused by a caller");
    client
}

pub fn shared_remote_client() -> Arc<Client> {
    let config = zotero_mcp::test_support::zotero_config_from_default_env();
    shared_remote_gateway(&config)
}

#[derive(Clone)]
pub struct FixtureClient {
    client: Arc<Client>,
    api_key: String,
    library_type: String,
    library_id: i64,
}

impl FixtureClient {
    /// Creates a new fixture client from a [`ZoteroConfig`].
    ///
    /// Requires an API key — returns an error if not configured.
    pub fn new(config: &ZoteroConfig) -> Result<Self> {
        Self::from_shared_client(config, shared_remote_gateway(config))
    }

    pub fn from_shared_client(config: &ZoteroConfig, client: Arc<Client>) -> Result<Self> {
        let api_key = config
            .api_key()
            .ok_or_else(|| anyhow::anyhow!("ZOTERO_API_KEY is required for fixture management (web API writes)"))?
            .to_owned();
        let library_id: i64 =
            config.library_id.parse().with_context(|| format!("invalid ZOTERO_LIBRARY_ID: {}", config.library_id))?;
        Ok(Self {
            client,
            api_key,
            library_type: config.library_type.clone(),
            library_id,
        })
    }

    /// Lists all collections in the library via the web API.
    ///
    /// Used by bootstrap to find the existing seeded collection and by cleanup
    /// to locate it for deletion.
    pub async fn list_collections(&self) -> Result<Vec<types::Collection>> {
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.list_collections()
                        .library_type(lt)
                        .library_id(library_id)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to list collections: {e}"))?;
        let collections = match rv.into_inner() {
            types::CollectionsResponse::CollectionArray(collections) => collections,
            types::CollectionsResponse::VersionMap(_) => {
                anyhow::bail!("collection list unexpectedly returned a versions map")
            }
        };
        Ok(collections)
    }

    /// Finds the seeded read test collection by name.
    ///
    /// Returns the collection if found, `None` otherwise. Used by bootstrap
    /// (to decide create-vs-refresh) and cleanup (to locate the collection).
    pub async fn find_read_test_collection(&self) -> Result<Option<types::Collection>> {
        let collections = self.list_collections().await?;
        Ok(collections.into_iter().find(|c| c.data.name == READ_TEST_COLLECTION_NAME))
    }

    /// Creates the seeded read test collection via the web API.
    ///
    /// Returns the created collection key.
    pub async fn create_read_test_collection(&self) -> Result<String> {
        self.create_collection_inner(READ_TEST_COLLECTION_NAME).await
    }

    /// Creates a collection with a custom name via the web API.
    ///
    /// Used by [`WriteFixtureGuard`] to create isolated test collections.
    /// Returns the created collection key.
    pub async fn create_collection(&self, name: &str) -> Result<String> {
        self.create_collection_inner(name).await
    }

    /// Shared collection-creation logic for the web API.
    ///
    /// Both [`create_read_test_collection`] and [`create_collection`] delegate
    /// here to avoid duplicating the request-building and response-parsing
    /// logic.
    async fn create_collection_inner(&self, name: &str) -> Result<String> {
        let collection_data = types::CollectionData {
            name: name.to_string(),
            key: None,
            parent_collection: None,
            relations: None,
            version: None,
        };
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::post(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let body = vec![collection_data.clone()];
                async move {
                    sdk.create_collections()
                        .library_type(lt)
                        .library_id(library_id)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .body(body)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create collection '{name}': {e}"))?;

        let response = rv.into_inner();
        response.success.get("0").map(|s| s.to_owned()).ok_or_else(|| {
            let failures: Vec<String> = response
                .failed
                .iter()
                .map(|(k, v)| format!("index {k}: {}", v.message.as_deref().unwrap_or("unknown error")))
                .collect();
            anyhow::anyhow!("Collection creation failed for '{name}': {}", failures.join("; "))
        })
    }

    /// Creates a journal article item in the specified collection.
    ///
    /// Returns the created item key.
    pub async fn create_journal_article(&self, collection_key: &str, title: &str) -> Result<String> {
        let item = types::ItemData {
            item_type: "journalArticle".to_string(),
            title: Some(title.to_string()),
            collections: vec![collection_key.to_string()],
            creators: Vec::new(),
            date_added: None,
            date_modified: None,
            key: None,
            parent_item: None,
            relations: None,
            tags: Vec::new(),
            version: None,
            note: None,
            link_mode: None,
            content_type: None,
            filename: None,
            md5: None,
            mtime: None,
        };
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::post(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let body = vec![item.clone()];
                async move {
                    sdk.create_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .body(body)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create item '{title}': {e}"))?;

        let response = rv.into_inner();
        response.success.get("0").map(|s| s.to_owned()).ok_or_else(|| {
            let failures: Vec<String> = response
                .failed
                .iter()
                .map(|(k, v)| format!("index {k}: {}", v.message.as_deref().unwrap_or("unknown error")))
                .collect();
            anyhow::anyhow!("Item creation failed for '{title}': {}", failures.join("; "))
        })
    }

    /// Retrieves a collection by key via the web API.
    ///
    /// Used by cleanup to read the collection version before deleting it
    /// (the Zotero API requires `If-Unmodified-Since-Version` for deletes).
    pub async fn get_collection(&self, collection_key: &str) -> Result<types::Collection> {
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let ck: types::GetCollectionCollectionKey =
            collection_key.try_into().map_err(|_| anyhow::anyhow!("invalid collection key: {collection_key}"))?;

        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ck = ck.clone();
                async move {
                    sdk.get_collection()
                        .library_type(lt)
                        .library_id(library_id)
                        .collection_key(ck)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get collection {collection_key}: {e}"))?;
        Ok(rv.into_inner())
    }

    /// Deletes a collection by key with a version precondition.
    ///
    /// The Zotero web API requires `If-Unmodified-Since-Version` for deletes
    /// (returns 428 Precondition Required without it). This method reads the
    /// collection's current version first, then deletes with that version.
    pub async fn delete_collection_versioned(&self, collection_key: &str) -> Result<()> {
        let collection = self.get_collection(collection_key).await?;
        let version = collection.version;
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let ck: types::DeleteCollectionCollectionKey =
            collection_key.try_into().map_err(|_| anyhow::anyhow!("invalid collection key: {collection_key}"))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        self.client
            .execute(RequestClass::delete(true), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ck = ck.clone();
                async move {
                    sdk.delete_collection()
                        .library_type(lt)
                        .library_id(library_id)
                        .collection_key(ck)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to delete collection {collection_key}: {e}"))?;
        Ok(())
    }

    /// Lists items in a collection via the web API.
    ///
    /// Used by cleanup to find and delete items before removing the collection.
    pub async fn list_collection_items(&self, collection_key: &str) -> Result<Vec<types::Item>> {
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let ck: types::ListCollectionItemsCollectionKey =
            collection_key.try_into().map_err(|_| anyhow::anyhow!("invalid collection key: {collection_key}"))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ck = ck.clone();
                async move {
                    sdk.list_collection_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .collection_key(ck)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to list items in collection {collection_key}: {e}"))?;
        Ok(rv.into_inner())
    }

    /// Deletes a single item by key with a version precondition.
    ///
    /// The Zotero web API requires `If-Unmodified-Since-Version` for deletes
    /// (returns 428 Precondition Required without it). This method reads the
    /// item's current version first, then deletes with that version.
    pub async fn delete_item_versioned(&self, item_key: &str) -> Result<()> {
        let item = self.get_item(item_key).await?;
        let version = item.version;
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let ik: types::DeleteItemItemKey =
            item_key.try_into().map_err(|_| anyhow::anyhow!("invalid item key: {item_key}"))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        self.client
            .execute(RequestClass::delete(true), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ik = ik.clone();
                async move {
                    sdk.delete_item()
                        .library_type(lt)
                        .library_id(library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to delete item {item_key}: {e}"))?;
        Ok(())
    }

    /// Retrieves a single item by key via the web API.
    ///
    /// Used by write integration tests to verify partial updates by reading
    /// back the item after a PATCH and asserting that only the patched fields
    /// changed.
    pub async fn get_item(&self, item_key: &str) -> Result<types::Item> {
        let lt: types::LibraryType = parse_library_type(&self.library_type).map_err(|e| anyhow::anyhow!(e))?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| anyhow::anyhow!("invalid item key: {item_key}"))?;
        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ik = ik.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(library_id)
                        .item_key(ik)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| anyhow::anyhow!("Failed to get item {item_key}: {e}"))?;
        Ok(rv.into_inner())
    }

    /// Patches an item with optimistic-concurrency version forwarding.
    pub async fn patch_item_versioned(
        &self,
        item_key: &str,
        expected_version: i64,
        patch: types::ItemPatch,
    ) -> Result<WriteResult, WriteError> {
        let lt: types::LibraryType =
            parse_library_type(&self.library_type).map_err(|e| WriteError::Config(e.to_string()))?;
        let ik: types::PatchItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.client.sdk().clone();
        let api_key = self.api_key.clone();
        let library_id = self.library_id;
        let rv = self
            .client
            .execute(RequestClass::patch(true), move || {
                let sdk = sdk.clone();
                let api_key = api_key.clone();
                let ik = ik.clone();
                let patch = patch.clone();
                async move {
                    sdk.patch_item()
                        .library_type(lt)
                        .library_id(library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(&api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|e| {
                if let Some(status) = e.status() {
                    if status.as_u16() == 412 {
                        return WriteError::Conflict {
                            item_key: item_key.to_string(),
                            expected_version,
                            server_version: None,
                        };
                    }
                    return WriteError::Api {
                        status: status.as_u16(),
                        message: format!("Zotero API returned {status}"),
                    };
                }
                WriteError::Config(e.to_string())
            })?;

        let new_version = rv
            .headers()
            .get("Last-Modified-Version")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| WriteError::Api {
                status: 200,
                message: "Missing Last-Modified-Version header on successful patch".to_string(),
            })?;

        Ok(WriteResult {
            item_key: item_key.to_string(),
            new_version,
        })
    }

    /// Returns the library type string (`"users"` or `"groups"`).
    pub fn library_type(&self) -> &str {
        &self.library_type
    }

    /// Returns the library ID as `i64`.
    pub fn library_id(&self) -> i64 {
        self.library_id
    }
}

// --- Bootstrap / Cleanup ---

/// Bootstraps the seeded read test collection and items.
///
/// Creates or refreshes the seeded read collection so that running bootstrap
/// twice produces the same state (idempotent). If the collection already
/// exists, it is deleted and recreated with fresh items — this avoids
/// duplicate items accumulating across repeated bootstrap runs.
///
/// All operations go through the Zotero **web API** (architecture invariant
/// #3: writes → web API only). Logs each action to the returned summary.
pub async fn bootstrap_read_fixtures(client: &FixtureClient) -> Result<BootstrapSummary> {
    let mut actions = Vec::new();

    // If the collection already exists, delete it for a clean slate.
    // This makes bootstrap idempotent: running it twice produces the same
    // final state (one collection with exactly the seeded items, no duplicates).
    if let Some(existing) = client.find_read_test_collection().await? {
        let old_key = existing.key.clone();
        actions.push(format!(
            "Found existing collection '{READ_TEST_COLLECTION_NAME}' (key: {old_key}) — deleting for refresh"
        ));
        client.delete_collection_versioned(&old_key).await?;
        actions.push(format!("Deleted old collection (key: {old_key})"));
    }

    // Create a fresh collection.
    let collection_key = client.create_read_test_collection().await?;
    actions.push(format!("Created collection '{READ_TEST_COLLECTION_NAME}' (key: {collection_key})"));

    // Create the seeded items.
    let mut item_keys = Vec::new();
    for title in READ_TEST_ITEM_TITLES {
        let item_key = client.create_journal_article(&collection_key, title).await?;
        actions.push(format!("Created item '{title}' (key: {item_key})"));
        item_keys.push(item_key);
    }

    Ok(BootstrapSummary {
        collection_key,
        item_keys,
        actions,
    })
}

/// Cleans up the seeded read test collection and its items.
///
/// Deletes all items in the collection first, then deletes the collection
/// itself. Logs each action to the returned summary. Returns a summary of
/// what was done.
///
/// If the collection is not found, logs that and returns an empty summary.
pub async fn cleanup_read_fixtures(client: &FixtureClient) -> Result<CleanupSummary> {
    let mut actions = Vec::new();

    let collection = match client.find_read_test_collection().await? {
        Some(c) => c,
        None => {
            actions.push(format!("Collection '{READ_TEST_COLLECTION_NAME}' not found — nothing to clean up"));
            return Ok(CleanupSummary {
                actions,
            });
        }
    };

    let collection_key = collection.key.clone();

    // Delete items in the collection first.
    let items = client.list_collection_items(&collection_key).await?;
    actions.push(format!(
        "Found {} items in collection '{READ_TEST_COLLECTION_NAME}' (key: {collection_key})",
        items.len()
    ));
    for item in &items {
        let item_key = &item.key;
        client.delete_item_versioned(item_key).await?;
        actions.push(format!("Deleted item (key: {item_key})"));
    }

    // Delete the collection itself.
    client.delete_collection_versioned(&collection_key).await?;
    actions.push(format!("Deleted collection '{READ_TEST_COLLECTION_NAME}' (key: {collection_key})"));

    Ok(CleanupSummary {
        actions,
    })
}

/// Summary of a bootstrap operation.
pub struct BootstrapSummary {
    /// The key of the seeded read test collection.
    pub collection_key: String,
    /// The keys of the created items.
    pub item_keys: Vec<String>,
    /// Human-readable action log entries.
    pub actions: Vec<String>,
}

/// Summary of a cleanup operation.
pub struct CleanupSummary {
    /// Human-readable action log entries.
    pub actions: Vec<String>,
}
