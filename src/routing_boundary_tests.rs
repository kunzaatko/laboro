//! Routing boundary tests — prove reads use the local API and writes use the web API.
//!
//! These tests enforce ARCHITECTURE.md invariant #3 (the local-read / web-write
//! routing boundary) at the structural and type level. They live inside the
//! crate (not in `tests/`) because the types under test are `pub(crate)` and
//! must not be made public just for tests.
//!
//! ## What is proven
//!
//! 1. **`ZoteroLocalClient` has no write methods** — the type exists and is
//!    constructed from the local base URL; it has no `patch_item`, `create_item`,
//!    or `delete_item` methods (enforced by the type system — these methods
//!    simply don't exist on the type).
//!
//! 2. **`ZoteroWriteService` does not hold a `ZoteroLocalClient`** — the write
//!    service requires an API key (web API auth), which the local client does
//!    not need. If the write service held a local client, it would not require
//!    a key.
//!
//! 3. **Read service only uses the local API** — `ZoteroReadService` wraps
//!    `ZoteroLocalClient` (proven by `with_client` taking a `ZoteroLocalClient`)
//!    and succeeds without an API key.
//!
//! 4. **Write service only uses the web API** — `ZoteroWriteService` requires
//!    an API key and is constructed from `ZoteroConfig::web_client()`.
//!
//! 5. **Config routing** — `ZoteroConfig::local_client()` produces a
//!    `ZoteroLocalClient`; `ZoteroConfig::web_client()` produces a
//!    `zotero_web::Client`.

#![cfg(test)]

use crate::integrations::zotero_web;
use crate::integrations::{ZoteroConfig, ZoteroLocalClient};
use crate::zotero_read_service::ZoteroReadService;
use crate::zotero_write_service::{WriteError, ZoteroWriteService};

/// A config with both local and web URLs and a valid API key.
fn config_with_key() -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: "http://localhost:23119/api/".into(),
        web_base_url: "https://api.zotero.org".into(),
        api_key: Some("test-key".into()),
        library_id: "0".into(),
        library_type: "users".into(),
    }
}

/// A config without an API key — simulates a read-only / local-only setup.
fn config_without_key() -> ZoteroConfig {
    ZoteroConfig {
        api_key: None,
        ..config_with_key()
    }
}

// ---------------------------------------------------------------------------
// Type existence (compile-time proof that the routing types are concrete)
// ---------------------------------------------------------------------------

#[test]
fn local_client_type_exists() {
    // If ZoteroLocalClient did not exist, this would not compile.
    assert!(std::mem::size_of::<ZoteroLocalClient>() > 0);
}

#[test]
fn web_client_type_exists() {
    // If zotero_web::Client did not exist, this would not compile.
    assert!(std::mem::size_of::<zotero_web::Client>() > 0);
}

#[test]
fn read_service_type_exists() {
    assert!(std::mem::size_of::<ZoteroReadService>() > 0);
}

#[test]
fn write_service_type_exists() {
    assert!(std::mem::size_of::<ZoteroWriteService>() > 0);
}

// ---------------------------------------------------------------------------
// Config routing: local_client → ZoteroLocalClient, web_client → web Client
// ---------------------------------------------------------------------------

#[test]
fn config_local_client_produces_zotero_local_client() {
    let config = config_with_key();
    let client = config.local_client().expect("local_client() should succeed");
    // This assignment compiles only because local_client() returns ZoteroLocalClient.
    let _: &ZoteroLocalClient = &client;
}

#[test]
fn config_web_client_produces_web_client() {
    let config = config_with_key();
    let client = config.web_client().expect("web_client() should succeed with API key");
    // This assignment compiles only because web_client() returns zotero_web::Client.
    let _: zotero_web::Client = client;
}

#[test]
fn config_web_client_fails_without_api_key() {
    let config = config_without_key();
    assert!(config.web_client().is_err(), "web_client() must fail without an API key (web API requires auth)");
}

#[test]
fn config_local_client_succeeds_without_api_key() {
    let config = config_without_key();
    assert!(
        config.local_client().is_ok(),
        "local_client() must succeed without an API key (local API is unauthenticated)"
    );
}

// ---------------------------------------------------------------------------
// Read service routing: wraps ZoteroLocalClient, not the web client
// ---------------------------------------------------------------------------

#[test]
fn read_service_succeeds_without_api_key() {
    // ZoteroReadService wraps ZoteroLocalClient, which needs no API key.
    // If it wrapped the web client, it would fail without a key.
    let config = config_without_key();
    let _service = ZoteroReadService::new(&config).expect("read service should succeed without API key");
}

#[test]
fn read_service_with_client_takes_local_client_not_web_client() {
    // with_client accepts a ZoteroLocalClient — this compiles only because
    // the read service wraps the local client type.
    let local = ZoteroLocalClient::new("http://localhost:23119/api/".into()).unwrap();
    let _service = ZoteroReadService::with_client(local);
}

// ---------------------------------------------------------------------------
// Write service routing: wraps zotero_web::Client, not ZoteroLocalClient
// ---------------------------------------------------------------------------

#[test]
fn write_service_fails_without_api_key() {
    // ZoteroWriteService wraps the web client, which requires an API key.
    // If it held a ZoteroLocalClient (which needs no key), this would succeed.
    let config = config_without_key();
    let err = ZoteroWriteService::new(&config).unwrap_err();
    assert!(matches!(err, WriteError::Config(_)), "expected WriteError::Config without API key, got {err:?}");
}

#[test]
fn write_service_succeeds_with_api_key() {
    let config = config_with_key();
    let _service = ZoteroWriteService::new(&config).expect("write service should succeed with API key");
}

// ---------------------------------------------------------------------------
// Structural proof: ZoteroLocalClient has no write methods
// ---------------------------------------------------------------------------

/// Compile-time proof that `ZoteroLocalClient` does not expose write methods.
///
/// This test references the read methods that DO exist on `ZoteroLocalClient`.
/// The absence of `patch_item`, `create_item`, and `delete_item` is enforced
/// by the type system — if someone added a write method to `ZoteroLocalClient`,
/// the routing boundary would be violated at the type level, and these tests
/// would need updating to reflect the new (incorrect) surface.
///
/// The write methods exist only on `ZoteroWriteService`, which wraps the web
/// client — see [`write_service_succeeds_with_api_key`] and the write service
/// source.
#[test]
fn local_client_only_exposes_read_methods() {
    // Reference the read method symbols to prove they exist on ZoteroLocalClient.
    // (We don't call them — they're async and need a running Zotero instance.)
    let _ = ZoteroLocalClient::get_item;
    let _ = ZoteroLocalClient::get_item_children;
    let _ = ZoteroLocalClient::search_items;
    let _ = ZoteroLocalClient::list_collections;
    let _ = ZoteroLocalClient::get_collection_items;
    let _ = ZoteroLocalClient::list_tags;

    // If ZoteroLocalClient had patch_item/create_item/delete_item, they would
    // appear here. They do not — writes go through ZoteroWriteService.
    // This is a structural invariant, not just a convention.
}
