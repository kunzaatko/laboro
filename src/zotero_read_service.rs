//! Shared Zotero read service — routes reads through the local API first.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero reads **prefer the LOCAL API** and fall back to an authenticated web
//! API path — see `ARCHITECTURE.md` invariant #3 and the `zotero-read-tools`
//! OpenSpec spec. Writes never route through here; they always go through the
//! web API via [`ZoteroWriteService`][super::zotero_write_service]. The formal
//! local-first / remote-fallback selection policy lives in
//! [`ZoteroDriver::read_service`][super::zotero_driver::ZoteroDriver::read_service].
//!
//! ## Role in the Layering (transitional)
//!
//! This module now provides shared read-domain contracts (`ReadError`,
//! `VersionedResponse`) and compatibility shims over the generic
//! [`ZoteroService`][super::zotero_service::ZoteroService] substrate.
//! MCP handlers route reads through [`ZoteroDriver::read_service`]
//! [super::zotero_driver::ZoteroDriver::read_service], while this module keeps
//! read helpers and error/context types stable for internal callers and
//! `test_support` re-exports.
//!
//! ## Generated Client Reuse
//!
//! All requests execute through the shared configurable `Client` execution
//! gateway around the progenitor-generated [`zotero_web::Client`], instantiated
//! against the **local** base URL. The local and web APIs share identical JSON
//! shapes for read responses, so the same generated client methods work against
//! both — the routing boundary is enforced by the base URL plus the selected
//! transport source, not by a separate client type.
//!
//! ## Version Context
//!
//! Every read method returns a [`VersionedResponse<T>`] carrying the
//! `Last-Modified-Version` header from the Zotero API. Downstream write/sync
//! flows forward this version as `If-Unmodified-Since-Version` for optimistic
//! concurrency (see the [`ZoteroWriteService`][super::zotero_write_service]).
//!
//! ## Cursor Pagination
//!
//! List endpoints (`search_items_advanced`, `list_collections_paged`,
//! `list_tags_paged`) return a [`VersionedResponse`] whose `total_results`
//! field carries the `Total-Results` header. Callers use this to determine
//! whether a next-page cursor should be returned. Cursors are opaque
//! base64-encoded offsets — the caller passes them back unchanged to resume.
//!
//! ## Native vs Semantic Search
//!
//! [`ZoteroReadService::search_items`] performs Zotero-native metadata search
//! (the `q` query parameter). This is distinct from semantic retrieval (Qdrant)
//! — see `ARCHITECTURE.md` invariant #8. The two search paths must not be
//! merged.

use crate::integrations::ZoteroApiError;
use progenitor_client::Error as ProgenitorError;

#[cfg(test)]
use crate::integrations::{extract_total_results, extract_version};
#[cfg(test)]
use base64::Engine as _;

/// A read response carrying the Zotero library version context.
///
/// The Zotero API returns `Last-Modified-Version` on every read response. This
/// wrapper preserves that version so downstream write/sync flows can forward it
/// as `If-Unmodified-Since-Version` (optimistic concurrency) without an extra
/// GET to discover the current version.
///
/// `library_version` is `Option` because the header may be absent on some
/// responses (e.g. error fallbacks); callers decide how to handle `None`.
///
/// `total_results` carries the `Total-Results` header from list endpoints,
/// used to determine whether a next-page cursor should be returned.
#[derive(Debug, Clone)]
pub struct VersionedResponse<T> {
    /// The decoded response payload.
    pub data: T,
    /// The `Last-Modified-Version` header value, when present.
    pub library_version: Option<i64>,
    /// The `Total-Results` header value, when present (list endpoints only).
    pub total_results: Option<u64>,
}

/// Errors from Zotero read operations.
///
/// Thin wrapper around [`ZoteroApiError`] so the read service exposes its own
/// error type (decoupling callers from the integration layer) without
/// duplicating the variant structure. The integration layer already provides
/// matchable `Http` / `Api` / `Config` variants; callers reach them via
/// [`ReadError::inner`].
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the service layer exposes matchable
/// error variants so callers (MCP handlers, index pipeline) can distinguish
/// transport failures from Zotero-level API errors and configuration issues.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct ReadError(#[from] ZoteroApiError);

impl ReadError {
    /// Returns the underlying integration-layer error.
    ///
    /// Callers match on this to distinguish `Http` / `Api` / `Config` cases.
    pub fn inner(&self) -> &ZoteroApiError {
        &self.0
    }
}

pub(crate) use crate::zotero_service::{CollectionListParams, SearchParams, TagListParams};

/// Encodes a pagination offset as an opaque base64 cursor.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn encode_cursor(offset: u64) -> String {
    crate::zotero_service::encode_cursor(offset)
}

/// Decodes an opaque base64 cursor back to a `u64` offset.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    crate::zotero_service::decode_cursor(cursor)
}

#[allow(dead_code)]
fn build_tag_query(tags_all: &[String], tags_any: &[String]) -> String {
    crate::zotero_service::build_tag_query(tags_all, tags_any)
}

#[allow(dead_code)]
fn build_item_type_query(item_types: &[String]) -> String {
    crate::zotero_service::build_item_type_query(item_types)
}

/// Parses a library ID string into an `i64`.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    crate::zotero_service::parse_library_id(s)
}

/// Maps a progenitor error to a [`ZoteroApiError`].
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
    crate::zotero_service::map_progenitor_error(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::LAST_MODIFIED_VERSION_HEADER;
    use crate::integrations::TOTAL_RESULTS_HEADER;

    #[test]
    fn extract_version_from_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("42"));
        assert_eq!(extract_version(&headers), Some(42));
    }

    #[test]
    fn extract_version_missing_header() {
        let headers = reqwest::header::HeaderMap::new();
        assert_eq!(extract_version(&headers), None);
    }

    #[test]
    fn extract_version_unparseable() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("not-a-number"));
        assert_eq!(extract_version(&headers), None);
    }

    #[test]
    fn extract_total_results_from_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(TOTAL_RESULTS_HEADER, reqwest::header::HeaderValue::from_static("123"));
        assert_eq!(extract_total_results(&headers), Some(123));
    }

    #[test]
    fn extract_total_results_missing() {
        let headers = reqwest::header::HeaderMap::new();
        assert_eq!(extract_total_results(&headers), None);
    }

    #[test]
    fn parse_library_id_valid() {
        assert_eq!(parse_library_id("0").unwrap(), 0);
        assert_eq!(parse_library_id("12345").unwrap(), 12345);
    }

    #[test]
    fn parse_library_id_invalid() {
        assert!(parse_library_id("abc").is_err());
        assert!(parse_library_id("").is_err());
    }

    #[test]
    fn map_progenitor_error_invalid_request_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("bad request".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, ZoteroApiError::Config(ref msg) if msg.contains("bad request")));
    }

    #[test]
    fn map_progenitor_error_custom_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::Custom("custom error".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, ZoteroApiError::Config(ref msg) if msg.contains("custom error")));
    }

    #[test]
    fn cursor_roundtrip() {
        for offset in [0u64, 1, 50, 100, 9999] {
            let cursor = encode_cursor(offset);
            let decoded = decode_cursor(Some(&cursor)).unwrap();
            assert_eq!(decoded, offset);
        }
    }

    #[test]
    fn cursor_none_returns_zero() {
        assert_eq!(decode_cursor(None).unwrap(), 0);
    }

    #[test]
    fn cursor_invalid_base64() {
        assert!(decode_cursor(Some("!!!not-base64!!!")).is_err());
    }

    #[test]
    fn cursor_invalid_utf8() {
        // Valid base64 but not valid UTF-8 when decoded
        let bad = base64::engine::general_purpose::STANDARD.encode([0xFF, 0xFE]);
        assert!(decode_cursor(Some(&bad)).is_err());
    }

    #[test]
    fn cursor_not_a_number() {
        let cursor = base64::engine::general_purpose::STANDARD.encode("not-a-number");
        assert!(decode_cursor(Some(&cursor)).is_err());
    }

    #[test]
    fn build_tag_query_empty() {
        assert_eq!(build_tag_query(&[], &[]), "");
    }

    #[test]
    fn build_tag_query_all_only() {
        let tags = vec!["foo".to_string(), "bar".to_string()];
        assert_eq!(build_tag_query(&tags, &[]), "foo & bar");
    }

    #[test]
    fn build_tag_query_any_only() {
        let tags = vec!["baz".to_string(), "qux".to_string()];
        assert_eq!(build_tag_query(&[], &tags), "baz || qux");
    }

    #[test]
    fn build_tag_query_both() {
        let all = vec!["foo".to_string()];
        let any = vec!["bar".to_string(), "baz".to_string()];
        assert_eq!(build_tag_query(&all, &any), "foo & bar || baz");
    }

    #[test]
    fn build_item_type_query_empty() {
        assert_eq!(build_item_type_query(&[]), "");
    }

    #[test]
    fn build_item_type_query_multiple() {
        let types = vec!["book".to_string(), "journalArticle".to_string()];
        assert_eq!(build_item_type_query(&types), "book || journalArticle");
    }
}
