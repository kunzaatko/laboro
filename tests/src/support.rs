//! Shared test support utilities for ZoteroMCP integration tests.
//!
//! This module holds common test helpers, assertion utilities, and shared
//! fixtures used across integration test suites.
//!
//! ## Contents
//!
//! - **Read integration test helpers**: utilities for validating the local read
//!   path against the seeded read collection (task 4.5).
//! - **Write integration test helpers**: utilities for exercising partial
//!   updates and optimistic-concurrency conflicts against self-created write
//!   fixtures (task 4.7).
//! - **Progenitor HTTP mock helpers**: generated-client unit test support using
//!   `httpmock` helpers from build output (task 4.8).

use zotero_mcp::integrations::ZoteroConfig;
use zotero_mcp::integrations::zotero_web::Client as WebClient;

/// Default local API base URL.
///
/// Matches the default in `ZoteroConfig::from_env()` and `ARCHITECTURE.md`
/// invariant #3.
pub const DEFAULT_LOCAL_BASE_URL: &str = "http://localhost:23119/api/";

/// Checks if the Zotero local API is available by attempting a simple GET.
///
/// Returns `true` if the local API responds, `false` otherwise. This is used
/// by read integration tests to fail clearly when Zotero is not running.
pub async fn is_local_api_available() -> bool {
    let config = ZoteroConfig::from_env();
    let client = match ZoteroReadServiceAdapter::new(&config) {
        Ok(c) => c,
        Err(_) => return false,
    };
    client.ping().await
}

/// A thin adapter over [`ZoteroReadService`](zotero_mcp::zotero_read_service::ZoteroReadService)
/// that provides a health-check method.
///
/// This is used by read integration tests to check if the local API is available
/// before running the test suite.
pub struct ZoteroReadServiceAdapter {
    #[allow(dead_code)]
    client: WebClient,
}

impl ZoteroReadServiceAdapter {
    /// Creates a new adapter from a [`ZoteroConfig`].
    pub fn new(config: &ZoteroConfig) -> Result<Self, String> {
        let client = config.local_client().map_err(|e| e.to_string())?;
        Ok(Self {
            client,
        })
    }

    /// Pings the local API by listing collections.
    ///
    /// Returns `true` if the API responds successfully, `false` otherwise.
    pub async fn ping(&self) -> bool {
        // We use a raw reqwest call instead of the generated client to avoid
        // pulling in the full read service for a simple availability check.
        // The local API requires no API key.
        let url = format!("{}users/0/collections", DEFAULT_LOCAL_BASE_URL);
        match reqwest::Client::new().get(&url).header("Zotero-API-Version", "3").send().await {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }
}

/// The error message printed when the read integration suite cannot find the
/// seeded fixtures or the local API is unavailable.
///
/// This message directs the contributor to run the bootstrap flow and sync
/// Zotero before retrying, per the spec requirement:
/// "Read integration suites SHALL fail clearly when bootstrap prerequisites
/// are missing."
pub const BOOTSTRAP_MISSING_MESSAGE: &str = "\
Zotero local API not available or seeded fixtures not found.

Before running the read integration suite:
  1. Ensure Zotero is running with the local API enabled.
  2. Run: cargo run --bin zotero-mcp-test-helper -- read-tests-bootstrap
  3. Sync Zotero (so the fixtures become visible through the local API).
  4. Re-run the read integration suite.

If the local API is available but fixtures are missing, the bootstrap has not
been run or the sync has not completed yet.";
