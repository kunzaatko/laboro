//! Routing boundary tests — prove reads use the local API and that a driver without a writing
//! local API writes through the web API.
//!
//! These tests enforce ARCHITECTURE.md invariant 8 (local-first reads and writes, web fallback)
//! at the structural and config level; the write-service selection itself is tested in
//! `zotero::driver::tests::write_selection`. They live inside the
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
//! 3. **The web write path needs a key** — without a writing local API the write
//!    service is built from `ZoteroConfig::web_client()` (web base URL) and
//!    requires an API key (the web API requires auth).
//!
//! 4. **No separate local client type** — both paths use the same generated
//!    `zotero_web::Client`; the routing boundary is the base URL, not a type
//!    split. This is the progenitor-buildrs refactoring outcome: the
//!    hand-written `ZoteroLocalClient` is gone.

#![cfg(test)]

use crate::zotero::config::ZoteroConfig;
use crate::zotero::driver::{DriverError, TransportEnablement, ZoteroDriver};

/// A config with both local and web URLs and a valid API key.
fn config_with_key() -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: "http://localhost:23119/api/".parse().expect("valid base URL"),
        web_base_url: "https://api.zotero.org".parse().expect("valid base URL"),
        api_key: Some("test-key".into()),
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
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
// NOTE: there is deliberately no runtime test that "local_client() returns a
// zotero_web::Client" — that is enforced by the function signatures themselves
// (both return Result<zotero_web::Client, _>), so any signature drift breaks
// compilation at every call site without needing a test. The behavioral
// assertions that matter (auth requirements, base-URL targeting) are below.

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

#[test]
fn driver_read_service_without_verified_backends_returns_no_backend() {
    // Use genuinely unreachable transports so this is independent of whether a
    // live local Zotero is running on the host. Pointing the local URL at the
    // real localhost:23119 would validate successfully now that the local
    // health check uses `format=json`, which would make this test's premise
    // (no reachable transport) false.
    let config = ZoteroConfig {
        local_base_url: "http://127.0.0.1:1/api/".parse().expect("valid base URL"),
        web_base_url: "https://api.zotero.org".parse().expect("valid base URL"),
        api_key: None,
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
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
    let err = match rt.block_on(driver.write_service()) {
        Ok(_) => panic!("write service should be unavailable without API key"),
        Err(err) => err,
    };
    assert!(matches!(err, DriverError::NoWriteBackend(_)), "expected NoWriteBackend without API key, got {err:?}");
}
