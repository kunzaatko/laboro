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

use crate::zotero::generated::zotero_web;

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
pub struct ZoteroConfig {
    /// Local API base URL (for reads). Typically `http://localhost:23119/api/`.
    pub local_base_url: String,
    /// Web API base URL (for reads fallback + writes). Typically
    /// `https://api.zotero.org`.
    pub web_base_url: String,
    /// Zotero API key (required for web API access, especially writes).
    /// Reads via the local API do not require a key.
    pub api_key: Option<String>,
    /// Library ID (numeric user ID or group ID). Use `0` for the locally
    /// logged-in user when targeting the local API.
    pub library_id: String,
    /// Library type: `"users"` or `"groups"`.
    pub library_type: String,
}

impl ZoteroConfig {
    /// Loads Zotero configuration from environment variables.
    ///
    /// Variables:
    /// - `ZOTERO_API_KEY` — API key (for web API; not needed for local reads)
    /// - `ZOTERO_LIBRARY_ID` — library ID (default: 0 for the local API)
    /// - `ZOTERO_LIBRARY_TYPE` — library type (default: users)
    /// - `ZOTERO_LOCAL_BASE_URL` — local API base URL (default: http://localhost:23119/api/)
    /// - `ZOTERO_WEB_BASE_URL` — web API base URL (default: https://api.zotero.org)
    ///
    /// This is infallible — all variables have sensible defaults. It is shared
    /// by the MCP server, the CLI, and the tests workspace member's helper binary.
    pub fn from_env() -> Self {
        let local_base_url =
            std::env::var("ZOTERO_LOCAL_BASE_URL").unwrap_or_else(|_| "http://localhost:23119/api/".into());
        let web_base_url = std::env::var("ZOTERO_WEB_BASE_URL").unwrap_or_else(|_| "https://api.zotero.org".into());
        let api_key = std::env::var("ZOTERO_API_KEY").ok().filter(|s| !s.is_empty());
        let library_id = std::env::var("ZOTERO_LIBRARY_ID").unwrap_or_else(|_| "0".into());
        let library_type = std::env::var("ZOTERO_LIBRARY_TYPE").unwrap_or_else(|_| "users".into()).to_lowercase();
        let library_type = match library_type.as_str() {
            "group" | "groups" => "groups".to_string(),
            _ => "users".to_string(),
        };

        Self {
            local_base_url,
            web_base_url,
            api_key,
            library_id,
            library_type,
        }
    }

    /// Builds a progenitor-generated [`zotero_web::Client`] targeting the
    /// **local** API base URL for reads.
    ///
    /// The local API requires no API key — reads are unauthenticated. The
    /// routing boundary is enforced by the base URL (`local_base_url`), not by
    /// a separate client type. The same generated `Client` type is used for
    /// both reads (local) and writes (web); the difference is the base URL and
    /// the methods called.
    ///
    /// Retained for the config-routing boundary tests; the shared execution
    /// gateway (`crate::zotero::client::Client`) now owns transport construction
    /// via `Source`, superseding direct `ZoteroConfig` client building.
    #[allow(dead_code)]
    pub fn local_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        Ok(zotero_web::Client::new(&self.local_base_url))
    }
    /// Builds a progenitor-generated web API [`zotero_web::Client`] for writes
    /// (and read fallback).
    ///
    /// Requires an API key — returns [`ZoteroApiError::Config`] if missing.
    /// The API key itself is not embedded in the client; it is passed to each
    /// generated method call as an explicit parameter (the `Zotero-API-Key`
    /// header parameter in the OpenAPI schema).
    ///
    /// Retained for the config-routing boundary tests; the shared execution
    /// gateway (`crate::zotero::client::Client`) now owns transport construction
    /// via `Source`, superseding direct `ZoteroConfig` client building.
    #[allow(dead_code)]
    pub fn web_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        if self.api_key.is_none() {
            return Err(ZoteroApiError::Config("API key required for web API access".into()));
        }
        Ok(zotero_web::Client::new(&self.web_base_url))
    }

    /// Returns the configured API key, or `None` if not set.
    ///
    /// Used by the write service to pass the key to each progenitor-generated
    /// method call.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }
}

/// Cloaks a secret (e.g. an API key) for safe inclusion in logs and error
/// messages: all characters except the first three are replaced by `*`.
///
/// Examples:
/// - `Some("abcdefgh")` → `"fgh*****"`
/// - `Some("ab")` → `"ab"` (nothing to hide below 3 chars)
/// - `None` → `"<unset>"`
///
/// The first three characters are kept so operators can correlate a configured
/// key against the one expected on the account without exposing it in full.
/// The API key itself must never be logged verbatim (see the verification
/// logging contract); this helper is the only sanctioned way to log it.
pub fn cloak_secret(secret: Option<&str>) -> String {
    match secret {
        None => "<unset>".to_string(),
        Some(s) if s.len() <= 3 => s.to_string(),
        Some(s) => {
            let visible = &s[3..];
            format!("{}{}", visible, "*".repeat(s.len() - 3))
        }
    }
}

// --- Shared Zotero client helpers ---
//
// These helpers are shared between the read and write surfaces of the
// [`zotero`][crate::zotero] module to avoid duplication.
// They live in the integration layer because they are transport-level concerns
// (HTTP header extraction, error-level normalization), not domain logic.

/// Header name for the Zotero library version returned on every response.
pub const LAST_MODIFIED_VERSION_HEADER: &str = "Last-Modified-Version";

/// Header name for the total result count returned on list endpoints.
pub const TOTAL_RESULTS_HEADER: &str = "Total-Results";

/// Extracts the `Last-Modified-Version` header from a response header map.
///
/// Returns `None` if the header is absent or unparseable. Read responses
/// generally include it; callers must handle `None` gracefully (on a success
/// write, a missing version header is an error; on a 412 error response, the
/// header may legitimately be absent).
pub fn extract_version(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    headers.get(LAST_MODIFIED_VERSION_HEADER).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<i64>().ok())
}

/// Extracts the `Total-Results` header from a list response header map.
///
/// Returns `None` if the header is absent or unparseable. Used to determine
/// whether a next-page cursor should be returned.
pub fn extract_total_results(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers.get(TOTAL_RESULTS_HEADER).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok())
}

/// Parses a library type string into the progenitor-generated canonical
/// [`LibraryType`] enum.
///
/// All operations that take the `libraryType` path parameter reference the
/// canonical `LibraryType` schema (`users`/`groups`), so every generated
/// builder consumes the same `types::LibraryType` type. The helper stays
/// generic over `FromStr` so callers (read and write services) can share one
/// parsing pathway and the test-support surface can reuse it.
///
/// The error string is formatted for `ZoteroApiError::Config` but returned as
/// a generic `String` so both [`ReadError`][crate::zotero::contracts::ReadError]
/// and [`WriteError`][crate::zotero::contracts::WriteError] can wrap it in
/// their respective `Config` variants.
pub fn parse_library_type<T: std::str::FromStr>(s: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    s.parse::<T>().map_err(|e| format!("invalid library type: {s} ({e})"))
}

/// Errors raised by the Zotero integration layer.
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the integration layer exposes
/// matchable error variants so callers (shared services) can distinguish
/// transport failures from Zotero-level API errors and configuration issues.
#[derive(Debug, thiserror::Error)]
pub enum ZoteroApiError {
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

#[cfg(test)]
mod tests {
    use crate::zotero::generated::zotero_web::types;

    use super::{
        LAST_MODIFIED_VERSION_HEADER, TOTAL_RESULTS_HEADER, extract_total_results, extract_version, parse_library_type,
    };

    #[test]
    fn extract_version_table() {
        fn headers_for(value: Option<&str>) -> reqwest::header::HeaderMap {
            let mut headers = reqwest::header::HeaderMap::new();
            if let Some(v) = value {
                headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_str(v).unwrap());
            }
            headers
        }

        // (raw header value, expected parsed version)
        let cases: &[(&str, Option<i64>)] =
            &[("42", Some(42)), ("0", Some(0)), ("-1", Some(-1)), ("not-a-number", None)];
        for (raw, expected) in cases {
            let headers = headers_for(Some(raw));
            assert_eq!(extract_version(&headers), *expected, "raw header value {raw:?}");
        }

        // Missing header also yields None.
        assert_eq!(extract_version(&headers_for(None)), None);
    }

    #[test]
    fn extract_total_results_table() {
        fn headers_for(value: Option<&str>) -> reqwest::header::HeaderMap {
            let mut headers = reqwest::header::HeaderMap::new();
            if let Some(v) = value {
                headers.insert(TOTAL_RESULTS_HEADER, reqwest::header::HeaderValue::from_str(v).unwrap());
            }
            headers
        }

        assert_eq!(extract_total_results(&headers_for(Some("123"))), Some(123));
        assert_eq!(extract_total_results(&headers_for(Some("0"))), Some(0));
        assert_eq!(extract_total_results(&headers_for(None)), None);
    }

    #[test]
    fn parse_library_type_canonical_valid() {
        let r: types::LibraryType = parse_library_type("users").expect("users should parse");
        assert!(matches!(r, types::LibraryType::Users));
        let r: types::LibraryType = parse_library_type("groups").expect("groups should parse");
        assert!(matches!(r, types::LibraryType::Groups));
    }

    #[test]
    fn parse_library_type_canonical_invalid() {
        let r: Result<types::LibraryType, String> = parse_library_type("invalid");
        assert!(r.is_err());
    }
}
