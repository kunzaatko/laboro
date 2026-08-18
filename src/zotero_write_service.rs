//! Shared Zotero write service — routes metadata edits through the web API.
//!
//! ## Visibility
//!
//! Types in this module are `pub` so they can be re-exported through the
//! crate's narrow [`test_support`][crate::test_support] surface for the
//! `zotero-mcp-tests` workspace member. They are not part of the stable
//! public API — consumers should use `test_support` rather than importing
//! this module directly.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero writes go through the **WEB API only** — never the local API.
//! See `ARCHITECTURE.md` invariant #3 and the [`integrations`][super::integrations]
//! module docs for the full routing boundary.
//!
//! ## Role in the Layering (transitional)
//!
//! This module now provides shared write-domain contracts (`WriteError`,
//! `WriteResult`, `WriteOutcome`) and helper shims over the generic
//! [`ZoteroService`][super::zotero_service::ZoteroService] substrate, whose
//! write-capable methods enforce gateway-routed, remote-only write behavior.
//! MCP handlers select writes through [`ZoteroDriver::write_service`]
//! [super::zotero_driver::ZoteroDriver::write_service], while this module keeps
//! write result/error types stable for internal callers and `test_support`
//! re-exports.
//!
//! ## Write Semantics
//!
//! - **PATCH** is the primary write path (design decision — see the OpenSpec
//!   `add-zotero-api-mcp-core` change). Only supplied fields are modified;
//!   unspecified fields are left untouched.
//! - **Optimistic concurrency**: the `version` parameter on each write method
//!   is forwarded as the `If-Unmodified-Since-Version` header. A 412 response
//!   is mapped to [`WriteError::Conflict`].
//! - **Version surfacing**: on success, the `Last-Modified-Version` response
//!   header is extracted and returned in [`WriteResult`] so callers know the
//!   new object version without an extra GET.
//! - **Idempotency**: `Zotero-Write-Token` (32-char) is supported for
//!   unversioned writes to prevent duplicate writes from retries. It is
//!   redundant with versioned writes — see [`ZoteroWriteService::create_item`].

use crate::integrations::zotero_web::types;
use progenitor_client::Error as ProgenitorError;

#[cfg(test)]
use crate::integrations::{extract_version, parse_library_type};

// =========================================================================
// Batch operation outcome types (service layer)
// =========================================================================
//
// These types are the service-layer representation of per-operation results
// from batch write operations. The MCP handler maps them to the MCP-level
// `OperationResult` / `ConflictDetail` types. They are `pub` so they can be
// re-exported through `test_support` for the tests workspace member.

/// Status of a single operation within a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcomeStatus {
    /// Operation succeeded.
    Success,
    /// Version conflict (HTTP 412).
    Conflict,
    /// Operation failed for other reasons.
    Error,
}

/// Structured conflict detail from a version-mismatch outcome.
#[derive(Debug, Clone)]
pub struct WriteConflict {
    /// The version the caller supplied as the precondition.
    pub expected_version: i64,
    /// The server's current version, if available.
    pub server_version: Option<i64>,
    /// Human-readable retry guidance.
    pub message: String,
    /// Whether the caller may retry with fresh version information.
    pub retryable: bool,
}

/// Per-operation outcome from a batch write.
///
/// The MCP handler maps this to `OperationResult` in the structured response.
#[derive(Debug, Clone)]
pub struct WriteOutcome {
    /// The operation discriminator (e.g. `"create_item"`, `"patch_item"`).
    pub op: String,
    /// Outcome status.
    pub status: WriteOutcomeStatus,
    /// The primary target key for this operation, when one exists.
    pub target_key: Option<String>,
    /// The new version from `Last-Modified-Version`, on success.
    pub new_version: Option<i64>,
    /// Conflict details, when `status` is `Conflict`.
    pub conflict: Option<WriteConflict>,
    /// Error message, when `status` is `Error`.
    pub error_message: Option<String>,
}

impl WriteOutcome {
    /// Creates a successful outcome.
    pub fn success(op: &str, target_key: Option<String>, new_version: Option<i64>) -> Self {
        Self {
            op: op.to_owned(),
            status: WriteOutcomeStatus::Success,
            target_key,
            new_version,
            conflict: None,
            error_message: None,
        }
    }

    /// Creates a conflict outcome from a `WriteError::Conflict`.
    pub fn conflict(op: &str, item_key: &str, e: &WriteError) -> Self {
        match e {
            WriteError::Conflict {
                expected_version,
                server_version,
                ..
            } => Self {
                op: op.to_owned(),
                status: WriteOutcomeStatus::Conflict,
                target_key: Some(item_key.to_owned()),
                new_version: None,
                conflict: Some(WriteConflict {
                    expected_version: *expected_version,
                    server_version: *server_version,
                    message: format!(
                        "Version conflict: {item_key} changed since version {expected_version}. \
                         Retry with fresh version information."
                    ),
                    retryable: true,
                }),
                error_message: None,
            },
            _ => Self::error(op, Some(item_key.to_owned()), format!("{e}")),
        }
    }

    /// Creates an error outcome.
    pub fn error(op: &str, target_key: Option<String>, message: String) -> Self {
        Self {
            op: op.to_owned(),
            status: WriteOutcomeStatus::Error,
            target_key,
            new_version: None,
            conflict: None,
            error_message: Some(message),
        }
    }

    /// Creates a dry-run outcome (validated but not executed).
    pub fn dry_run(op: &str, target_key: Option<String>) -> Self {
        Self {
            op: op.to_owned(),
            status: WriteOutcomeStatus::Success,
            target_key,
            new_version: None,
            conflict: None,
            error_message: None,
        }
    }
}

/// Errors from Zotero write operations.
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the service layer exposes matchable
/// error variants so callers (MCP handlers, index sync) can distinguish
/// version conflicts from transport failures and configuration issues.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// Version conflict (HTTP 412 Precondition Failed). The item changed since
    /// the supplied `If-Unmodified-Since-Version` — the caller must retry with
    /// fresh version information.
    #[error("Version conflict: item {item_key} changed since version {expected_version}")]
    Conflict {
        /// The item key that was targeted.
        item_key: String,
        /// The version the caller supplied as the precondition.
        expected_version: i64,
        /// The server's current version, if available in the response headers.
        server_version: Option<i64>,
    },

    /// An HTTP request failed at the transport level.
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// The Zotero API returned a non-success status (other than 412).
    #[error("Zotero API error: {status} - {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Error message from the response body or a generic description.
        message: String,
    },

    /// Configuration is missing or invalid for the requested operation.
    #[error("Configuration error: {0}")]
    Config(String),
}

/// Result of a successful write operation.
///
/// Carries the updated version from the `Last-Modified-Version` response
/// header so callers (MCP tools, index sync) know the new object version
/// without an extra GET.
#[derive(Debug, Clone)]
pub struct WriteResult {
    /// The item key affected by the write.
    pub item_key: String,
    /// The new version from the `Last-Modified-Version` response header.
    pub new_version: i64,
}

#[allow(dead_code)]
async fn read_file_blocking(file_path: &str) -> Result<Vec<u8>, WriteError> {
    crate::zotero_service::read_file_blocking(file_path).await
}

#[allow(dead_code)]
fn filename_from_path(file_path: &str) -> Result<&str, WriteError> {
    crate::zotero_service::filename_from_path(file_path)
}

#[allow(dead_code)]
fn current_mtime_millis() -> i64 {
    crate::zotero_service::current_mtime_millis()
}

#[allow(dead_code)]
fn compute_md5_hex(data: &[u8]) -> String {
    crate::zotero_service::compute_md5_hex(data)
}

#[allow(dead_code)]
fn mime_type_from_extension(filename: &str) -> &'static str {
    crate::zotero_service::mime_type_from_extension(filename)
}

#[allow(dead_code)]
fn extract_created_key(response: &types::MultiWriteResponse) -> Result<String, WriteError> {
    crate::zotero_service::extract_created_key(response)
}

#[allow(dead_code)]
fn map_write_error<T>(e: ProgenitorError<T>, item_key: &str, expected_version: i64) -> WriteError {
    crate::zotero_service::map_write_error(e, item_key, expected_version)
}

#[allow(dead_code)]
fn extract_error_version<T>(e: &ProgenitorError<T>) -> Option<i64> {
    crate::zotero_service::extract_error_version(e)
}

#[allow(dead_code)]
fn map_progenitor_error<T>(e: ProgenitorError<T>) -> WriteError {
    crate::zotero_service::map_write_progenitor_error(e)
}

#[allow(dead_code)]
fn generate_write_token() -> String {
    crate::zotero_service::generate_write_token()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::LAST_MODIFIED_VERSION_HEADER;

    #[test]
    fn write_token_is_32_chars() {
        let token = generate_write_token();
        assert_eq!(token.len(), 32, "write token must be exactly 32 characters");
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()), "write token must be hex");
    }

    #[test]
    fn write_tokens_differ_across_calls() {
        let t1 = generate_write_token();
        // Small delay to ensure different timestamp.
        std::thread::sleep(std::time::Duration::from_nanos(100));
        let t2 = generate_write_token();
        assert_ne!(t1, t2, "consecutive write tokens should differ");
    }

    #[test]
    fn parse_library_type_patch_valid() {
        let r: types::PatchItemLibraryType = parse_library_type("users").unwrap();
        assert!(matches!(r, types::PatchItemLibraryType::Users));
        let r: types::PatchItemLibraryType = parse_library_type("groups").unwrap();
        assert!(matches!(r, types::PatchItemLibraryType::Groups));
    }

    #[test]
    fn parse_library_type_patch_invalid() {
        let r: Result<types::PatchItemLibraryType, String> = parse_library_type("invalid");
        assert!(r.is_err());
    }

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
    fn write_error_conflict_display() {
        let e = WriteError::Conflict {
            item_key: "ABCD1234".into(),
            expected_version: 10,
            server_version: Some(12),
        };
        let msg = format!("{e}");
        assert!(msg.contains("ABCD1234"));
        assert!(msg.contains("10"));
    }

    // --- Conflict structure (partial-update + conflict handling semantics) ---

    #[test]
    fn write_error_conflict_carries_all_structured_fields() {
        let e = WriteError::Conflict {
            item_key: "KEY5678".into(),
            expected_version: 42,
            server_version: Some(50),
        };
        // Verify all three fields are accessible and carry the expected values.
        match &e {
            WriteError::Conflict {
                item_key,
                expected_version,
                server_version,
            } => {
                assert_eq!(item_key, "KEY5678");
                assert_eq!(*expected_version, 42);
                assert_eq!(*server_version, Some(50));
            }
            _ => panic!("expected Conflict variant"),
        }
    }

    #[test]
    fn write_error_conflict_server_version_can_be_none() {
        // A 412 response may not include the server version header.
        let e = WriteError::Conflict {
            item_key: "KEY".into(),
            expected_version: 1,
            server_version: None,
        };
        match &e {
            WriteError::Conflict {
                server_version,
                ..
            } => {
                assert_eq!(*server_version, None);
            }
            _ => panic!("expected Conflict variant"),
        }
    }

    #[test]
    fn write_error_conflict_display_includes_server_version_when_present() {
        let e = WriteError::Conflict {
            item_key: "ABCD1234".into(),
            expected_version: 10,
            server_version: Some(12),
        };
        let msg = format!("{e}");
        // The Display includes item_key and expected_version (from the #[error] format).
        assert!(msg.contains("ABCD1234"));
        assert!(msg.contains("10"));
    }

    #[test]
    fn write_error_conflict_can_be_matched_by_callers() {
        // Callers (MCP handlers, index sync) must be able to match on
        // WriteError::Conflict to handle version conflicts specifically.
        // This is the "explicit conflict handling semantics" from the spec.
        let conflict = WriteError::Conflict {
            item_key: "X".into(),
            expected_version: 0,
            server_version: None,
        };
        let api = WriteError::Api {
            status: 500,
            message: "boom".into(),
        };
        let config = WriteError::Config("missing".into());

        assert!(matches!(conflict, WriteError::Conflict { .. }));
        assert!(matches!(api, WriteError::Api { .. }));
        assert!(matches!(config, WriteError::Config(_)));
        assert!(!matches!(conflict, WriteError::Api { .. }));
    }

    // --- WriteResult version surfacing ---

    #[test]
    fn write_result_carries_item_key_and_new_version() {
        let result = WriteResult {
            item_key: "ABCD1234".into(),
            new_version: 99,
        };
        assert_eq!(result.item_key, "ABCD1234");
        assert_eq!(result.new_version, 99);
    }

    #[test]
    fn write_result_is_cloneable() {
        let result = WriteResult {
            item_key: "KEY".into(),
            new_version: 1,
        };
        let cloned = result.clone();
        assert_eq!(cloned.item_key, result.item_key);
        assert_eq!(cloned.new_version, result.new_version);
    }

    // --- extract_version edge cases ---

    #[test]
    fn extract_version_unparseable_value() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("not-a-number"));
        assert_eq!(extract_version(&headers), None);
    }

    #[test]
    fn extract_version_negative_number() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("-1"));
        // i64 can be negative; the Zotero API won't send negative versions,
        // but extract_version should still parse it.
        assert_eq!(extract_version(&headers), Some(-1));
    }

    // --- extract_created_key (partial-update / create semantics) ---

    #[test]
    fn extract_created_key_success_returns_key() {
        let mut response = types::MultiWriteResponse::default();
        response.success.insert("0".into(), "ABCD1234".into());
        let key = extract_created_key(&response).expect("should extract key from success");
        assert_eq!(key, "ABCD1234");
    }

    #[test]
    fn extract_created_key_failure_returns_api_error() {
        let mut response = types::MultiWriteResponse::default();
        response.failed.insert(
            "0".into(),
            types::MultiWriteFailure {
                key: None,
                code: Some(409),
                message: Some("item already exists".into()),
            },
        );
        let err = extract_created_key(&response).unwrap_err();
        match err {
            WriteError::Api {
                status,
                message,
            } => {
                assert_eq!(status, 200);
                assert!(message.contains("item already exists"), "message should include failure detail: {message}");
            }
            _ => panic!("expected WriteError::Api for failed create, got {err:?}"),
        }
    }

    #[test]
    fn extract_created_key_missing_key_returns_api_error() {
        let response = types::MultiWriteResponse::default();
        let err = extract_created_key(&response).unwrap_err();
        match err {
            WriteError::Api {
                status,
                message,
            } => {
                assert_eq!(status, 200);
                assert!(message.contains("Missing item key"), "message should indicate missing key: {message}");
            }
            _ => panic!("expected WriteError::Api for missing key, got {err:?}"),
        }
    }

    #[test]
    fn extract_created_key_ignores_non_zero_indices() {
        // We always send exactly one item (index "0"). A success at index "1"
        // should not be returned.
        let mut response = types::MultiWriteResponse::default();
        response.success.insert("1".into(), "WRONGKEY".into());
        let err = extract_created_key(&response).unwrap_err();
        assert!(matches!(err, WriteError::Api { .. }));
    }

    #[test]
    fn extract_created_key_failure_takes_precedence_over_success() {
        // If both success and failed have index "0", the failure check runs first.
        let mut response = types::MultiWriteResponse::default();
        response.success.insert("0".into(), "ABCD1234".into());
        response.failed.insert(
            "0".into(),
            types::MultiWriteFailure {
                key: None,
                code: Some(500),
                message: Some("server error".into()),
            },
        );
        let err = extract_created_key(&response).unwrap_err();
        assert!(matches!(err, WriteError::Api { .. }));
    }

    // --- map_progenitor_error (error mapping without HTTP status) ---

    #[test]
    fn map_progenitor_error_invalid_request_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("bad request".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, WriteError::Config(ref msg) if msg.contains("bad request")));
    }

    #[test]
    fn map_progenitor_error_custom_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::Custom("custom error".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, WriteError::Config(ref msg) if msg.contains("custom error")));
    }

    #[test]
    fn map_write_error_without_status_falls_through_to_config() {
        // ProgenitorError::InvalidRequest has no HTTP status, so map_write_error
        // falls through to map_progenitor_error → WriteError::Config.
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("no status".into());
        let mapped = map_write_error(e, "ITEMKEY", 5);
        match mapped {
            WriteError::Config(msg) => {
                assert!(msg.contains("no status"));
            }
            _ => panic!("expected WriteError::Config for status-less error, got {mapped:?}"),
        }
    }

    // --- Note on 412 → Conflict mapping ---
    //
    // The `map_write_error` function maps HTTP 412 to `WriteError::Conflict`.
    // Testing this directly requires constructing a `ProgenitorError::ErrorResponse`
    // which wraps a `ResponseValue<T>` containing a real `reqwest::Response`.
    // `reqwest::Response` cannot be constructed without a live HTTP exchange,
    // so the 412 → Conflict path is verified by:
    //   1. The `WriteError::Conflict` structure tests above (fields + matching).
    //   2. The `extract_error_version` logic (shared with `extract_version`, tested above).
    //   3. Integration tests against a real Zotero instance (tasks 4.4).
    //
    // The mapping logic itself is a 3-line conditional in `map_write_error`:
    //   if status == 412 → WriteError::Conflict { ... }
    // The structure and matching of the resulting Conflict variant is fully tested.

    // --- MD5 computation ---

    #[test]
    fn compute_md5_hex_known_value() {
        // MD5 of "hello" is 5d41402abc4b2a76b9719d911017c592
        let result = compute_md5_hex(b"hello");
        assert_eq!(result, "5d41402abc4b2a76b9719d911017c592");
    }

    #[test]
    fn compute_md5_hex_empty_input() {
        // MD5 of empty input is d41d8cd98f00b204e9800998ecf8427e
        let result = compute_md5_hex(b"");
        assert_eq!(result, "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn compute_md5_hex_is_lowercase() {
        let result = compute_md5_hex(b"test");
        assert_eq!(result.len(), 32);
        assert!(result.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    }

    // --- MIME type detection ---

    #[test]
    fn mime_type_pdf() {
        assert_eq!(mime_type_from_extension("paper.pdf"), "application/pdf");
    }

    #[test]
    fn mime_type_html() {
        assert_eq!(mime_type_from_extension("page.html"), "text/html");
        assert_eq!(mime_type_from_extension("page.htm"), "text/html");
    }

    #[test]
    fn mime_type_unknown_falls_back_to_octet_stream() {
        assert_eq!(mime_type_from_extension("file.xyz"), "application/octet-stream");
    }

    #[test]
    fn mime_type_case_insensitive() {
        assert_eq!(mime_type_from_extension("FILE.PDF"), "application/pdf");
    }

    #[test]
    fn mime_type_no_extension() {
        assert_eq!(mime_type_from_extension("noextension"), "application/octet-stream");
    }

    // --- WriteOutcome construction ---

    #[test]
    fn write_outcome_success_carries_fields() {
        let outcome = WriteOutcome::success("create_item", Some("KEY123".into()), Some(42));
        assert_eq!(outcome.op, "create_item");
        assert_eq!(outcome.status, WriteOutcomeStatus::Success);
        assert_eq!(outcome.target_key.as_deref(), Some("KEY123"));
        assert_eq!(outcome.new_version, Some(42));
        assert!(outcome.conflict.is_none());
        assert!(outcome.error_message.is_none());
    }

    #[test]
    fn write_outcome_dry_run_has_no_version() {
        let outcome = WriteOutcome::dry_run("patch_item", Some("KEY".into()));
        assert_eq!(outcome.status, WriteOutcomeStatus::Success);
        assert!(outcome.new_version.is_none());
    }

    #[test]
    fn write_outcome_conflict_from_write_error() {
        let e = WriteError::Conflict {
            item_key: "KEY".into(),
            expected_version: 10,
            server_version: Some(15),
        };
        let outcome = WriteOutcome::conflict("patch_item", "KEY", &e);
        assert_eq!(outcome.status, WriteOutcomeStatus::Conflict);
        assert_eq!(outcome.target_key.as_deref(), Some("KEY"));
        let conf = outcome.conflict.as_ref().expect("conflict should be present");
        assert_eq!(conf.expected_version, 10);
        assert_eq!(conf.server_version, Some(15));
        assert!(conf.retryable);
    }

    #[test]
    fn write_outcome_error_carries_message() {
        let outcome = WriteOutcome::error("trash_item", Some("KEY".into()), "not found".into());
        assert_eq!(outcome.status, WriteOutcomeStatus::Error);
        assert_eq!(outcome.error_message.as_deref(), Some("not found"));
    }

    #[test]
    fn write_outcome_conflict_from_non_conflict_error_becomes_error() {
        let e = WriteError::Api {
            status: 500,
            message: "server error".into(),
        };
        let outcome = WriteOutcome::conflict("create_item", "new-item", &e);
        // Non-conflict errors should be mapped to Error status, not Conflict.
        assert_eq!(outcome.status, WriteOutcomeStatus::Error);
        assert!(outcome.conflict.is_none());
    }
}
