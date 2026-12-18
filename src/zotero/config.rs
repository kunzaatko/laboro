//! Zotero API access configuration and the local/web routing boundary.
//!
//! ## Zotero Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero exposes two distinct API surfaces with different capabilities. The
//! routing between them is architectural and must never be inverted:
//!
//! ```text
//! LOCAL API (reads; writes from Zotero 10):
//!   - Base URL: http://localhost:23119/api/
//!   - Auth: none for reads; writes carry a local key (Zotero-API-Key, granted
//!     through Zotero's authorization dialog) and Zotero-Server-ID
//!   - Methods: GET; from Zotero 10 also PATCH, POST, DELETE (older versions
//!     answer writes with 404/405/501)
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
//!               writes → local API when it can write, else web API; chosen
//!               once per operation before its first write, never switched.
//! ```
//!
//! See `ARCHITECTURE.md` invariant 8 and the `local-first-writes` OpenSpec
//! change for the full rationale.

use reqwest::Url;

use crate::zotero::generated::zotero_web;
use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};
use crate::zotero::transport::ZoteroApiError;

/// Configuration for Zotero API access.
///
/// Captures the two API surfaces as explicit fields so that the routing
/// decision is visible in configuration, not hidden inside client constructors.
///
/// ## Routing Boundary
///
/// Zotero reads and writes go to the LOCAL API (`local_base_url`) first and to
/// the WEB API (`web_base_url`) as fallback; see the module docs and
/// `ARCHITECTURE.md` invariant 8.
#[derive(Debug, Clone)]
pub struct ZoteroConfig {
    /// Local API base URL (reads, and writes from Zotero 10). Typically `http://localhost:23119/api/`.
    pub local_base_url: Url,
    /// Web API base URL (read and write fallback). Typically
    /// `https://api.zotero.org`.
    pub web_base_url: Url,
    /// Zotero API key (required for web API access, especially web writes).
    /// Reads via the local API do not require a key.
    pub api_key: Option<String>,
    /// Active library: type plus numeric user or group ID. ID `0` selects the
    /// locally logged-in user when targeting the local API.
    pub library: LibraryIdentity,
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
    pub fn local_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        Ok(zotero_web::Client::new(self.local_sdk_base())?)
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
    pub fn web_client(&self) -> Result<zotero_web::Client, ZoteroApiError> {
        if self.api_key.is_none() {
            return Err(ZoteroApiError::Config("API key required for web API access".into()));
        }
        Ok(zotero_web::Client::new(self.web_sdk_base())?)
    }

    /// Local base URL in the form the generated SDK expects.
    pub fn local_sdk_base(&self) -> &str {
        sdk_base(&self.local_base_url)
    }

    /// Web base URL in the form the generated SDK expects.
    pub fn web_sdk_base(&self) -> &str {
        sdk_base(&self.web_base_url)
    }

    /// Returns the configured API key, or `None` if not set.
    ///
    /// Used by the write service to pass the key to each progenitor-generated
    /// method call.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }
}

/// The generated SDK appends `/path` to its base string, so the base must not end in a slash:
/// `https://api.zotero.org/` and the default `http://localhost:23119/api/` would otherwise
/// produce `//path`. Zotero's local server tolerates `//` on library routes but answers 404 for
/// others, such as `/api//local/authorize`.
fn sdk_base(url: &Url) -> &str {
    url.as_str().trim_end_matches('/')
}

impl From<LibraryType> for zotero_web::types::LibraryType {
    fn from(value: LibraryType) -> Self {
        match value {
            LibraryType::Users => Self::Users,
            LibraryType::Groups => Self::Groups,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(local: &str, web: &str) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: local.parse().expect("valid base URL"),
            web_base_url: web.parse().expect("valid base URL"),
            api_key: None,
            library: LibraryIdentity::new(LibraryType::Users, 0),
        }
    }

    /// The generated SDK builds request URLs as `{baseurl}/path`.
    fn request_url(base: &str) -> String {
        format!("{}/creatorFields", zotero_web::Client::new(base).unwrap().baseurl)
    }

    #[test]
    fn sdk_request_urls_match_the_configured_base_string() {
        let config = config("http://localhost:23119/api/", "https://api.zotero.org");
        assert_eq!(request_url(config.web_sdk_base()), "https://api.zotero.org/creatorFields");
        assert_eq!(request_url(config.local_sdk_base()), "http://localhost:23119/api/creatorFields");

        let slashed = self::config("http://127.0.0.1:1/api", "https://api.zotero.org/");
        assert_eq!(request_url(slashed.web_sdk_base()), "https://api.zotero.org/creatorFields");
        assert_eq!(request_url(slashed.local_sdk_base()), "http://127.0.0.1:1/api/creatorFields");
    }
}
