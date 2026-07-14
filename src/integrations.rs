#![allow(dead_code)]

//! External service clients and transport adapters.
//!
//! Owns Zotero, Qdrant, and MinerU HTTP clients, normalizing transport concerns
//! to domain outputs. Must not contain domain logic or depend on MCP handlers.
//!
//! ## Zotero Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero exposes two distinct API surfaces with different capabilities. The
//! routing between them is architectural and must never be inverted:
//!
//! ```text
//! LOCAL API (reads only):
//!   - Base URL: http://localhost:23119/api/
//!   - Auth: none
//!   - Methods: GET only (write requests return 405/501)
//!   - User ID: pass 0 for the locally logged-in user
//!   - Must be enabled in Zotero preferences
//!
//! WEB API (reads + writes):
//!   - Base URL: https://api.zotero.org
//!   - Auth: Zotero-API-Key header
//!   - Methods: GET (reads), PATCH (partial updates), POST (create), DELETE
//!   - Version headers:
//!       If-Unmodified-Since-Version (request, optimistic concurrency)
//!       Last-Modified-Version (response, current object/library version)
//!   - Conflict: 412 Precondition Failed on version mismatch
//!
//! ROUTING RULE: reads → local API (primary), web API (fallback).
//!               writes → web API ONLY.
//! ```
//!
//! See `ARCHITECTURE.md` invariant #3 and the `add-zotero-api-mcp-core`
//! OpenSpec change for the full rationale.

pub(crate) mod zotero_web;

/// Configuration for Zotero API access.
///
/// Captures the local-read / web-write routing boundary as explicit fields so
/// that the routing decision is visible in configuration, not hidden inside
/// client constructors.
///
/// ## Routing Boundary
///
/// Zotero reads go through the LOCAL API (`local_base_url`).
/// Zotero writes go through the WEB API (`web_base_url`).
/// This routing is architectural and must never be inverted — see the module
/// docs and `ARCHITECTURE.md` invariant #3.
#[derive(Debug, Clone)]
pub(crate) struct ZoteroConfig {
    /// Local API base URL (for reads). Typically `http://localhost:23119/api/`.
    pub(crate) local_base_url: String,
    /// Web API base URL (for reads fallback + writes). Typically
    /// `https://api.zotero.org`.
    pub(crate) web_base_url: String,
    /// Zotero API key (required for web API access, especially writes).
    /// Reads via the local API do not require a key.
    pub(crate) api_key: Option<String>,
    /// Library ID (numeric user ID or group ID). Use `0` for the locally
    /// logged-in user when targeting the local API.
    pub(crate) library_id: String,
    /// Library type: `"users"` or `"groups"`.
    pub(crate) library_type: String,
}

impl ZoteroConfig {
    /// Builds a progenitor-generated [`zotero_web::Client`] targeting the
    /// **local** API base URL for reads.
    ///
    /// The local API requires no API key — reads are unauthenticated. The
    /// routing boundary is enforced by the base URL (`local_base_url`), not by
    /// a separate client type. The same generated `Client` type is used for
    /// both reads (local) and writes (web); the difference is the base URL and
    /// the methods called.
    pub(crate) fn local_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        Ok(zotero_web::Client::new(&self.local_base_url))
    }

    /// Builds a progenitor-generated web API [`zotero_web::Client`] for writes
    /// (and read fallback).
    ///
    /// Requires an API key — returns [`ZoteroApiError::Config`] if missing.
    /// The API key itself is not embedded in the client; it is passed to each
    /// generated method call as an explicit parameter (the `Zotero-API-Key`
    /// header parameter in the OpenAPI schema).
    pub(crate) fn web_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        if self.api_key.is_none() {
            return Err(ZoteroApiError::Config("API key required for web API access".into()));
        }
        Ok(zotero_web::Client::new(&self.web_base_url))
    }

    /// Returns the configured API key, or `None` if not set.
    ///
    /// Used by the write service to pass the key to each progenitor-generated
    /// method call.
    pub(crate) fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }
}

/// Errors raised by the Zotero integration layer.
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the integration layer exposes
/// matchable error variants so callers (shared services) can distinguish
/// transport failures from Zotero-level API errors and configuration issues.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ZoteroApiError {
    /// An HTTP request failed at the transport level.
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    /// The Zotero API returned a non-success status with a message.
    #[error("Zotero API error: {status} - {message}")]
    Api {
        status: u16,
        message: String,
    },
    /// The configuration is missing or invalid for the requested operation.
    #[error("Configuration error: {0}")]
    Config(String),
}
