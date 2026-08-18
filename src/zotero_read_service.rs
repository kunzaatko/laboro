//! Shared read-domain contracts and helpers for Zotero reads.
//!
//! This module defines the stable read-facing types re-exported by
//! `test_support` (`ReadError`, `VersionedResponse`) plus small shared helpers
//! used by the driver/router boundary (`parse_library_id`, cursor helpers).

use crate::integrations::ZoteroApiError;
use progenitor_client::Error as ProgenitorError;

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
pub(crate) fn encode_cursor(offset: u64) -> String {
    crate::zotero_service::encode_cursor(offset)
}

/// Decodes an opaque base64 cursor back to a `u64` offset.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    crate::zotero_service::decode_cursor(cursor)
}

/// Parses a library ID string into an `i64`.
pub(crate) fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    crate::zotero_service::parse_library_id(s)
}

/// Maps a progenitor error to a [`ZoteroApiError`].
pub(crate) fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
    crate::zotero_service::map_progenitor_error(e)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    use super::*;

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
}
