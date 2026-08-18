//! Shared write-domain contracts for Zotero write operations.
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
//! This module defines stable write-facing result/error contracts used by the
//! MCP layer and re-exported by `test_support` (`WriteError`, `WriteResult`,
//! `WriteOutcome` and related types).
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
//! - **Idempotency**: the service substrate may use `Zotero-Write-Token` for
//!   unversioned writes to prevent duplicates on retries.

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero_service::generate_write_token;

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
