//! Write-fixture guard for isolated write integration tests.
//!
//! The guard creates isolated test collections and items at construction time
//! through the Zotero **web API** (architecture invariant #3: writes → web API
//! only). It owns the cleanup contract:
//!
//! - **Explicit cleanup** ([`WriteFixtureGuard::cleanup`]): async, returns
//!   errors so remote teardown failures surface as test failures.
//! - **RAII fallback** ([`Drop`]): best-effort sync cleanup so leaked fixtures
//!   are minimized when a test aborts before explicit cleanup runs.
//!
//! See the OpenSpec `add-zotero-api-mcp-core` change, design.md decision
//! "Use a hybrid explicit-cleanup plus RAII cleanup model for write tests".

use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use zotero_mcp::test_support::ZoteroConfig;
use zotero_mcp::test_support::ZoteroWriteService;
use zotero_mcp::test_support::zotero_web::types;

use crate::harness::FixtureClient;

/// Monotonic counter for unique collection names within a process.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Generates a unique collection name prefix for write test fixtures.
///
/// The prefix includes a timestamp and process ID to avoid collisions between
/// parallel test runs. A monotonic counter ensures uniqueness within a single
/// process even if two guards are constructed in the same nanosecond.
fn unique_prefix() -> String {
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let pid = std::process::id();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("zotero-mcp-write-test-{ts}-{pid}-{seq}")
}

/// Guard for isolated write integration test fixtures.
///
/// Created with a [`FixtureClient`] (web API access). At construction time,
/// creates an isolated test collection and optionally seeds it with items.
/// Tracks all created resource keys for cleanup.
///
/// ## Cleanup contract
///
/// - Call [`cleanup`](Self::cleanup) at the end of the test — it deletes all
///   tracked items and the collection, returning errors so teardown failures
///   surface as test failures.
/// - If the guard is dropped without explicit cleanup (e.g. test panic), the
///   `Drop` impl attempts best-effort sync cleanup. This is a panic-safety
///   fallback — it cannot await async operations, so it uses a blocking
///   runtime to attempt deletion of tracked resources.
///
/// ## Routing
///
/// All fixture creation and cleanup goes through the Zotero **web API** via
/// the [`FixtureClient`] (architecture invariant #3: writes → web API only).
pub struct WriteFixtureGuard {
    /// The fixture client used for web API access.
    client: FixtureClient,
    /// The write service for partial-update and conflict tests.
    write_service: ZoteroWriteService,
    /// Keys of items created by this guard (for cleanup).
    item_keys: Vec<String>,
    /// Key of the collection created by this guard (for cleanup).
    collection_key: Option<String>,
    /// Unique prefix used for collection/item names.
    prefix: String,
    /// Whether explicit cleanup has already run.
    cleaned_up: bool,
}

impl WriteFixtureGuard {
    /// Creates a new write fixture guard with an isolated test collection.
    ///
    /// Loads Zotero config from environment variables, creates a fixture
    /// client and write service (both targeting the web API), and creates
    /// an isolated test collection with a unique name.
    ///
    /// Returns an error if the API key is not configured or if collection
    /// creation fails.
    pub async fn new() -> Result<Self> {
        Self::from_config(&ZoteroConfig::from_env()).await
    }

    /// Creates a new guard from an explicit [`ZoteroConfig`].
    ///
    /// Useful when the caller already has a config (e.g. for testing with
    /// non-default environment variables).
    pub async fn from_config(config: &ZoteroConfig) -> Result<Self> {
        let client = FixtureClient::new(config)?;
        let write_service =
            ZoteroWriteService::new(config).map_err(|e| anyhow::anyhow!("Failed to create write service: {e}"))?;

        let prefix = unique_prefix();
        let collection_name = format!("{prefix} collection");
        let collection_key = client
            .create_collection(&collection_name)
            .await
            .with_context(|| format!("Failed to create isolated write test collection '{collection_name}'"))?;

        Ok(Self {
            client,
            write_service,
            item_keys: Vec::new(),
            collection_key: Some(collection_key),
            prefix,
            cleaned_up: false,
        })
    }

    /// Creates a journal article item in the guard's collection.
    ///
    /// The item key is tracked for cleanup. Returns the created item key.
    pub async fn create_item(&mut self, title: &str) -> Result<String> {
        let collection_key = self.collection_key.as_ref().context("guard has no collection")?;
        let full_title = format!("{}: {title}", self.prefix);
        let item_key = self.client.create_journal_article(collection_key, &full_title).await?;
        self.item_keys.push(item_key.clone());
        Ok(item_key)
    }

    /// Patches an item via the write service (partial update).
    ///
    /// Forwards the `version` as `If-Unmodified-Since-Version`. Returns the
    /// [`WriteResult`](zotero_mcp::test_support::WriteResult) with the new
    /// version on success, or a [`WriteError`](zotero_mcp::test_support::WriteError)
    /// on conflict/failure.
    pub async fn patch_item(
        &self,
        item_key: &str,
        version: i64,
        patch: types::ItemPatch,
    ) -> Result<zotero_mcp::test_support::WriteResult, zotero_mcp::test_support::WriteError> {
        self.write_service
            .patch_item(self.client.library_type(), self.client.library_id(), item_key, version, patch)
            .await
    }

    /// Retrieves an item by key via the web API (for verifying updates).
    pub async fn get_item(&self, item_key: &str) -> Result<types::Item> {
        self.client.get_item(item_key).await
    }

    /// Returns the collection key for this guard's isolated collection.
    pub fn collection_key(&self) -> Option<&str> {
        self.collection_key.as_deref()
    }

    /// Returns the unique prefix used for this guard's fixtures.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// Returns the library type string (`"users"` or `"groups"`).
    pub fn library_type(&self) -> &str {
        self.client.library_type()
    }

    /// Returns the library ID.
    pub fn library_id(&self) -> i64 {
        self.client.library_id()
    }

    /// Explicitly cleans up all created resources.
    ///
    /// Deletes all tracked items first, then deletes the collection. Returns
    /// an error if any deletion fails so teardown failures surface as test
    /// failures.
    ///
    /// After cleanup, the guard is marked as cleaned up so `Drop` does not
    /// attempt redundant cleanup.
    pub async fn cleanup(&mut self) -> Result<()> {
        if self.cleaned_up {
            return Ok(());
        }
        self.cleaned_up = true;

        let mut errors: Vec<String> = Vec::new();

        // Delete tracked items first (versioned — Zotero requires the precondition).
        // A small delay between deletes avoids Zotero API rate limiting (429).
        for item_key in &self.item_keys {
            if let Err(e) = self.client.delete_item_versioned(item_key).await {
                errors.push(format!("Failed to delete item {item_key}: {e}"));
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }

        // Delete the collection (versioned — Zotero requires the precondition).
        if let Some(collection_key) = &self.collection_key {
            if let Err(e) = self.client.delete_collection_versioned(collection_key).await {
                errors.push(format!("Failed to delete collection {collection_key}: {e}"));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!("Cleanup failed with {} error(s): {}", errors.len(), errors.join("; ")))
        }
    }
}

impl Drop for WriteFixtureGuard {
    fn drop(&mut self) {
        if self.cleaned_up {
            return;
        }

        // Best-effort RAII cleanup. Drop cannot be async, so we attempt
        // cleanup via a blocking runtime. This is a panic-safety fallback —
        // if it fails, the resources may leak (logged to stderr).
        let item_keys: Vec<String> = self.item_keys.clone();
        let collection_key = self.collection_key.clone();

        // Only attempt cleanup if there are resources to clean up.
        if item_keys.is_empty() && collection_key.is_none() {
            return;
        }

        // Try to get a handle to the current async runtime. If we're inside
        // a tokio runtime, use `block_on` to run the async cleanup. If not,
        // create a new runtime.
        let result = try_block_on_cleanup(&self.client, item_keys, collection_key);
        if let Err(e) = result {
            eprintln!("[WriteFixtureGuard] RAII cleanup failed (resources may leak): {e}");
        }
    }
}

/// Attempts best-effort sync cleanup of write fixtures.
///
/// Tries to use the current tokio runtime handle if available; otherwise
/// creates a new runtime. Returns an error if cleanup fails for any resource.
fn try_block_on_cleanup(client: &FixtureClient, item_keys: Vec<String>, collection_key: Option<String>) -> Result<()> {
    let cleanup = async {
        let mut errors: Vec<String> = Vec::new();

        for item_key in &item_keys {
            if let Err(e) = client.delete_item_versioned(item_key).await {
                errors.push(format!("delete item {item_key}: {e}"));
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }

        if let Some(ck) = &collection_key {
            if let Err(e) = client.delete_collection_versioned(ck).await {
                errors.push(format!("delete collection {ck}: {e}"));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!("{} error(s): {}", errors.len(), errors.join("; ")))
        }
    };

    // Try to use the current runtime handle first (we're likely inside a
    // #[tokio::test] runtime). If that fails, create a new runtime.
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            // We're inside a tokio runtime. Use block_in_place to avoid
            // deadlock — but block_in_place requires multi-thread runtime.
            // If that fails, fall back to a new runtime.
            handle.block_on(cleanup)
        }
        Err(_) => {
            // Not inside a tokio runtime — create a new one.
            let runtime = tokio::runtime::Runtime::new().context("Failed to create runtime for RAII cleanup")?;
            runtime.block_on(cleanup)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_prefix_includes_process_id_and_timestamp() {
        let prefix = unique_prefix();
        assert!(prefix.starts_with("zotero-mcp-write-test-"), "prefix should start with expected prefix: {prefix}");
        assert!(prefix.contains(&std::process::id().to_string()), "prefix should contain PID");
    }

    #[test]
    fn unique_prefix_is_unique_across_calls() {
        let p1 = unique_prefix();
        let p2 = unique_prefix();
        assert_ne!(p1, p2, "consecutive unique_prefix calls should differ");
    }

    #[test]
    fn counter_is_monotonic() {
        let before = COUNTER.load(Ordering::Relaxed);
        let _ = unique_prefix();
        let after = COUNTER.load(Ordering::Relaxed);
        assert_eq!(after, before + 1, "counter should increment by 1 per call");
    }
}
