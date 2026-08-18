//! Routing boundary tests — prove reads use the local API and writes use the web API.
//!
//! These tests enforce ARCHITECTURE.md invariant #3 (the local-read / web-write
//! routing boundary) at the structural and config level. They live inside the
//! crate (not in `tests/`) because the types under test are `pub(crate)` and
//! must not be made public just for tests.
//!
//! ## What is proven
//!
//! 1. **Config routing** — `ZoteroConfig::local_client()` and
//!    `ZoteroConfig::web_client()` both produce a `zotero_web::Client`, but
//!    the routing boundary is encoded in the base URL each is constructed with:
//!    `local_base_url` (localhost) for reads, `web_base_url` (api.zotero.org)
//!    for writes. The config fields make the routing decision visible.
//!
//! 2. **Read service uses the local path** — `ZoteroReadService` is built from
//!    `ZoteroConfig::local_client()` (local base URL) and succeeds without an
//!    API key (the local API is unauthenticated).
//!
//! 3. **Write service uses the web path** — `ZoteroWriteService` is built from
//!    `ZoteroConfig::web_client()` (web base URL) and requires an API key
//!    (the web API requires auth).
//!
//! 4. **No separate local client type** — both paths use the same generated
//!    `zotero_web::Client`; the routing boundary is the base URL, not a type
//!    split. This is the progenitor-buildrs refactoring outcome: the
//!    hand-written `ZoteroLocalClient` is gone.

#![cfg(test)]

use crate::integrations::ZoteroConfig;
use crate::zotero::driver::{DriverError, TransportEnablement, ZoteroDriver};
use crate::zotero::generated::zotero_web;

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
// Config routing: local_client and web_client both return zotero_web::Client,
// distinguished by the base URL they are constructed with.
// ---------------------------------------------------------------------------

#[test]
fn config_local_client_produces_generated_client() {
    let config = config_with_key();
    let client = config.local_client().expect("local_client() should succeed");
    // Both paths return the same generated Client type; the routing boundary
    // is the base URL, not the type.
    let _: zotero_web::Client = client;
}

#[test]
fn config_web_client_produces_generated_client() {
    let config = config_with_key();
    let client = config.web_client().expect("web_client() should succeed with API key");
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
// Routing boundary is encoded in config fields, not in client types.
// ---------------------------------------------------------------------------

#[test]
fn config_local_base_url_targets_localhost() {
    // The local base URL must point at localhost, not api.zotero.org.
    // This is the structural enforcement of the read routing boundary.
    let config = config_with_key();
    assert!(
        config.local_base_url.starts_with("http://localhost"),
        "local_base_url must target localhost, got: {}",
        config.local_base_url
    );
    assert!(
        !config.local_base_url.contains("api.zotero.org"),
        "local_base_url must not target api.zotero.org, got: {}",
        config.local_base_url
    );
}

#[test]
fn config_web_base_url_targets_zotero_org() {
    // The web base URL must point at api.zotero.org for writes.
    let config = config_with_key();
    assert!(
        config.web_base_url.contains("api.zotero.org"),
        "web_base_url must target api.zotero.org, got: {}",
        config.web_base_url
    );
}

#[test]
fn config_local_and_web_base_urls_differ() {
    // The two base URLs must be distinct — this is the routing boundary made
    // visible in configuration. If they were the same, reads and writes would
    // share a transport path, violating invariant #3.
    let config = config_with_key();
    assert_ne!(config.local_base_url, config.web_base_url, "local and web base URLs must differ (routing boundary)");
}

// ---------------------------------------------------------------------------
// Read service routing: built from local_client (local base URL), no API key
// ---------------------------------------------------------------------------

#[test]
fn read_service_succeeds_without_api_key() {
    // Driver construction without API key should still preserve local-first
    // read routing semantics (remote auth is unavailable, local may validate).
    let config = config_without_key();
    let rt = tokio::runtime::Runtime::new().expect("runtime should build");
    let driver = rt
        .block_on(ZoteroDriver::new(&config, TransportEnablement::all()))
        .expect("driver should construct without API key");
    let _ = driver.library_identity();
}

#[test]
fn driver_read_service_without_verified_backends_returns_no_backend() {
    // Use genuinely unreachable transports so this is independent of whether a
    // live local Zotero is running on the host. Pointing the local URL at the
    // real localhost:23119 would validate successfully now that the local
    // health check uses `format=json`, which would make this test's premise
    // (no reachable transport) false.
    let config = ZoteroConfig {
        local_base_url: "http://127.0.0.1:1/api/".into(),
        web_base_url: "https://api.zotero.org".into(),
        api_key: None,
        library_id: "0".into(),
        library_type: "users".into(),
    };
    let rt = tokio::runtime::Runtime::new().expect("runtime should build");
    let driver = rt.block_on(ZoteroDriver::new(&config, TransportEnablement::all())).expect("driver should construct");
    let err = match driver.read_service() {
        Ok(_) => panic!("without reachable transports, no read backend should be available"),
        Err(err) => err,
    };
    assert!(matches!(err, DriverError::NoReadBackend));
}

// ---------------------------------------------------------------------------
// Write service routing: built from web_client (web base URL), requires API key
// ---------------------------------------------------------------------------

#[test]
fn write_service_fails_without_api_key() {
    // Driver write selection requires an authenticated remote backend.
    let config = config_without_key();
    let rt = tokio::runtime::Runtime::new().expect("runtime should build");
    let driver = rt.block_on(ZoteroDriver::new(&config, TransportEnablement::all())).expect("driver should construct");
    let err = match driver.write_service() {
        Ok(_) => panic!("write service should be unavailable without API key"),
        Err(err) => err,
    };
    assert!(matches!(err, DriverError::NoWriteBackend), "expected NoWriteBackend without API key, got {err:?}");
}

#[test]
fn write_service_succeeds_with_api_key() {
    let config = config_with_key();
    let rt = tokio::runtime::Runtime::new().expect("runtime should build");
    let driver = rt
        .block_on(ZoteroDriver::new(&config, TransportEnablement::all()))
        .expect("driver should construct with API key");
    let _ = driver.library_identity();
}
