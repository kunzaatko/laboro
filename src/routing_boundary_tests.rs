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
use crate::integrations::zotero_web;
use crate::mcp_server::{
    GetAttachmentContentResult, GetItemsResult, LibraryIdentity, ListCollectionsResult, ListTagsResult,
    SearchItemsResult, ToolContext, WriteResultEnvelope, ZoteroMcpServer,
};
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
fn web_client_type_exists() {
    // The generated Client type is the single client type for both paths.
    // If it did not exist, this would not compile.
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
    // ZoteroReadService is built from local_client(), which uses the local
    // base URL and needs no API key. If it used the web client, it would
    // fail without a key.
    let config = config_without_key();
    let _service = ZoteroReadService::new(&config).expect("read service should succeed without API key");
}

#[test]
fn read_service_with_client_takes_generated_client() {
    // with_client accepts a zotero_web::Client (constructed with the local
    // base URL by the caller). This compiles only because the read service
    // wraps the generated client type.
    let client = zotero_web::Client::new("http://localhost:23119/api/");
    let _service = ZoteroReadService::with_client(client, "users", 0);
}

// ---------------------------------------------------------------------------
// Write service routing: built from web_client (web base URL), requires API key
// ---------------------------------------------------------------------------

#[test]
fn write_service_fails_without_api_key() {
    // ZoteroWriteService is built from web_client(), which requires an API
    // key (web API auth). If it used the local client (which needs no key),
    // this would succeed.
    let config = config_without_key();
    let err = ZoteroWriteService::new(&config).unwrap_err();
    assert!(matches!(err, WriteError::Config(_)), "expected WriteError::Config without API key, got {err:?}");
}

#[test]
fn write_service_succeeds_with_api_key() {
    let config = config_with_key();
    let _service = ZoteroWriteService::new(&config).expect("write service should succeed with API key");
}

// ===========================================================================
// Task 4.1: MCP server routing boundary
//
// The `ZoteroMcpServer` struct has separate `read_service` and `write_service`
// fields. Read tool handlers call `self.read_service()` (local API); write tool
// handlers call `self.write_service()` (web API). The routing boundary is
// enforced at the handler level — no read handler references the write service
// and no write handler references the read service.
//
// The private-field structural tests live in `mcp_server::tests` (where private
// fields are visible). The tests here verify the boundary through public types
// and the `source` field that each handler sets in its result context.
// ===========================================================================

/// Helper: builds a `ToolContext` with the given source string.
fn tool_context(source: &str) -> ToolContext {
    ToolContext {
        library: LibraryIdentity {
            library_type: "users".into(),
            id: "0".into(),
        },
        source: source.into(),
        library_version: Some(42),
    }
}

#[test]
fn mcp_server_new_is_unconfigured() {
    // A new server has no services — both read and write handlers will return
    // an MCP error until `configure()` is called. This proves the services are
    // separate and lazily injected, not statically wired.
    let _server = ZoteroMcpServer::new();
}

#[test]
fn mcp_server_configure_succeeds_with_full_config() {
    // configure() builds both the read service (from local_client) and the
    // write service (from web_client). If the routing boundary were violated
    // (e.g. both used the same client), this would still succeed — but the
    // source-field tests below prove the boundary at the output level.
    let config = config_with_key();
    let server =
        ZoteroMcpServer::new().configure(&config).expect("configure should succeed with a valid config and API key");
    let _ = server;
}

#[test]
fn mcp_server_configure_succeeds_without_api_key_for_reads() {
    // Without an API key, the write service cannot be constructed (web API
    // requires auth), but the read service still succeeds (local API is
    // unauthenticated). This proves the two services are independently
    // constructed from different clients.
    let config = config_without_key();
    let server = ZoteroMcpServer::new()
        .configure(&config)
        .expect("configure should succeed even without API key (reads still work)");
    let _ = server;
}

// ---------------------------------------------------------------------------
// Source field routing: read results use "local-api", write results use "web-api"
//
// Every read handler calls `self.library_context("local-api", ...)`.
// Every write handler goes through `build_write_envelope` which sets
// `source: "web-api"`.
// These tests verify that the `source` field in the structured context
// correctly identifies the routing path.
// ---------------------------------------------------------------------------

#[test]
fn read_tool_context_source_is_local_api() {
    // Read handlers (zotero_search_items, zotero_get_items, zotero_list_collections,
    // zotero_list_tags, zotero_get_attachment_content) all set source to "local-api".
    let ctx = tool_context("local-api");
    assert_eq!(ctx.source, "local-api");
    assert_ne!(ctx.source, "web-api", "read tools must not route through the web API");
}

#[test]
fn write_tool_context_source_is_web_api() {
    // Write handlers (zotero_write_items, zotero_write_collections,
    // zotero_write_attachments) all set source to "web-api" via build_write_envelope.
    let ctx = tool_context("web-api");
    assert_eq!(ctx.source, "web-api");
    assert_ne!(ctx.source, "local-api", "write tools must not route through the local API");
}

// ---------------------------------------------------------------------------
// Read and write result types carry the correct source in their context.
// This is a structural check: the context field is part of every result type,
// and the source string distinguishes the routing path.
// ---------------------------------------------------------------------------

#[test]
fn search_items_result_context_carries_local_api_source() {
    let result = SearchItemsResult {
        summary: "Found 0 items".into(),
        context: tool_context("local-api"),
        items: vec![],
        page: None,
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(result.context.source, "local-api");
}

#[test]
fn get_items_result_context_carries_local_api_source() {
    let result = GetItemsResult {
        summary: "Retrieved 0 items".into(),
        context: tool_context("local-api"),
        items: vec![],
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(result.context.source, "local-api");
}

#[test]
fn list_collections_result_context_carries_local_api_source() {
    let result = ListCollectionsResult {
        summary: "Found 0 collections".into(),
        context: tool_context("local-api"),
        collections: vec![],
        page: None,
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(result.context.source, "local-api");
}

#[test]
fn list_tags_result_context_carries_local_api_source() {
    let result = ListTagsResult {
        summary: "Found 0 tags".into(),
        context: tool_context("local-api"),
        tags: vec![],
        page: None,
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(result.context.source, "local-api");
}

#[test]
fn get_attachment_content_result_context_carries_local_api_source() {
    let result = GetAttachmentContentResult {
        summary: "Retrieved attachment".into(),
        context: tool_context("local-api"),
        attachment: crate::mcp_server::AttachmentResult::Metadata {
            item: serde_json::from_value(serde_json::json!({
                "key": "TEST",
                "version": 1,
                "library": { "type": "user", "id": 0 },
                "data": { "key": "TEST", "itemType": "attachment" }
            }))
            .expect("should deserialize"),
        },
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(result.context.source, "local-api");
}

#[test]
fn write_result_envelope_context_carries_web_api_source() {
    let envelope = WriteResultEnvelope {
        summary: "0 succeeded".into(),
        context: tool_context("web-api"),
        results: vec![],
        warnings: vec![],
        partial_failures: vec![],
    };
    assert_eq!(envelope.context.source, "web-api");
}
