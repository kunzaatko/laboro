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

/// Checks if the Zotero local API is available by attempting a simple GET.
///
/// Returns `true` if the local API responds, `false` otherwise. This is used
/// by read integration tests to fail clearly when Zotero is not running.
///
/// The probe URL is built from `zotero_mcp::test_support::zotero_config_from_default_env()` so it respects
/// non-default `ZOTERO_LOCAL_BASE_URL`, `ZOTERO_LIBRARY_ID`, and
/// `ZOTERO_LIBRARY_TYPE` settings.
pub async fn is_local_api_available() -> bool {
    let config = zotero_mcp::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    let url =
        format!("{}{}/{}/collections", config.local_base_url, config.library.library_type, config.library.library_id);
    // The local API requires no API key — reads are unauthenticated.
    match reqwest::Client::new().get(&url).header("Zotero-API-Version", "3").send().await {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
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
  2. Run: cargo run -p zotero-mcp-tests --bin zotero-mcp-test-helper -- read-tests-bootstrap
  3. Sync Zotero (so the fixtures become visible through the local API).
  4. Re-run the read integration suite.

If the local API is available but fixtures are missing, the bootstrap has not
been run or the sync has not completed yet.";
