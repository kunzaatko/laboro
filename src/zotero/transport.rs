//! Transport-level helpers shared by the Zotero read and write surfaces:
//! response-header extraction, secret cloaking, and the transport error type.

/// Cloaks a secret (e.g. an API key) for safe inclusion in logs and error
/// messages: only the first three characters are kept, the rest become `*`.
///
/// Examples:
/// - `Some("abcdefgh")` → `"abc*****"`
/// - `Some("ab")` → `"***"` (too short to show any of it)
/// - `None` → `"<unset>"`
///
/// The prefix lets operators correlate a configured key with the one expected
/// on the account without exposing it. The API key itself must never be
/// logged verbatim (see the verification logging contract); this helper is
/// the only sanctioned way to log it.
pub fn cloak_secret(secret: Option<&str>) -> String {
    const VISIBLE: usize = 3;
    match secret {
        None => "<unset>".to_string(),
        Some(s) => {
            let len = s.chars().count();
            if len <= VISIBLE {
                return "*".repeat(VISIBLE);
            }
            let prefix: String = s.chars().take(VISIBLE).collect();
            format!("{prefix}{}", "*".repeat(len - VISIBLE))
        }
    }
}

#[cfg(test)]
mod cloak_tests {
    use super::cloak_secret;

    #[test]
    fn keeps_only_a_short_prefix() {
        assert_eq!(cloak_secret(Some("abcdefgh")), "abc*****");
        assert_eq!(cloak_secret(Some("ab")), "***");
        assert_eq!(cloak_secret(Some("abc")), "***");
        assert_eq!(cloak_secret(None), "<unset>");
        // Characters, not bytes: no panic and no partial character on non-ASCII input.
        assert_eq!(cloak_secret(Some("ééééé")), "ééé**");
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

/// The `Zotero-Server-ID` response header (local API only): the identity of
/// the Zotero instance that produced local object versions.
pub const SERVER_ID_HEADER: &str = "Zotero-Server-ID";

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

/// Extracts the `Zotero-Server-ID` header from a response header map.
///
/// Returns `None` if the header is absent or not valid UTF-8. Local API
/// responses carry it; web responses generally do not.
pub fn server_id_from(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers.get(SERVER_ID_HEADER).and_then(|value| value.to_str().ok()).map(str::to_owned)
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
    use super::{LAST_MODIFIED_VERSION_HEADER, TOTAL_RESULTS_HEADER, extract_total_results, extract_version};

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
}
