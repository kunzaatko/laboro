//! Zotero consumer-facing contracts.
//!
//! ## Ownership
//!
//! This module owns the concrete domain contracts that cross the [`crate::zotero`]
//! curated facade. These are the types consumers (`delivery::mcp::tools`, indexing)
//! depend on — concrete DTOs, read options, version/page values, write outcomes,
//! partial failures, conflicts, and domain errors. Generated SDK types are
//! mapped **inside** `zotero` and never appear in consumer-facing signatures,
//! MCP schemas, indexing contracts, or Qdrant payload contracts.
//!
//! Contracts are concrete `struct`/`enum` types (per `ARCHITECTURE.md`), not
//! traits.
//!
//! ## Visibility
//!
//! Types defined here are `pub(crate)` by default and re-exported through the
//! curated [`crate::zotero`] facade. A narrow subset (write outcomes/errors,
//! [`VersionedResponse`], read errors) is additionally surfaced through the
//! crate's [`crate::test_support`] module for the `zotero-mcp-tests` workspace
//! member.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero reads go through the **local API**, writes through the **WEB API
//! only** — never both. See `ARCHITECTURE.md` invariant #3 for the full routing
//! boundary.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::integrations::ZoteroApiError;
use crate::zotero::generated::zotero_web;

// =========================================================================
// Read contracts
// =========================================================================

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
/// Thin wrapper around [`ZoteroApiError`] so the read surface exposes its own
/// error type (decoupling callers from the integration layer) without
/// duplicating the variant structure. The integration layer already provides
/// matchable `Http` / `Api` / `Config` variants; callers reach them via
/// [`ReadError::inner`].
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

// =========================================================================
// Read result DTO contracts
// =========================================================================
//
// These concrete contracts wrap the generated SDK types so that generated SDK
// types never appear in consumer-facing signatures, MCP schemas, or indexing
// contracts. Mapping SDK -> contract happens inside `zotero`. Serialization is
// delegated via `#[serde(transparent)]` so the wire shape is identical.
// `Deref` exposes the underlying values to consumers (e.g. ingestion) without
// leaking the generated type name.

macro_rules! contract_dto {
    ($(#[$doc:meta])* pub struct $name:ident( $inner:ty );) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Serialize, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(pub(crate) $inner);

        impl From<$inner> for $name {
            fn from(inner: $inner) -> Self {
                $name(inner)
            }
        }

        impl std::ops::Deref for $name {
            type Target = $inner;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
    };
}

contract_dto! {
    /// A Zotero item with its full metadata, serialized identically to the
    /// Zotero API item JSON.
    pub struct Item(zotero_web::types::Item);
}

contract_dto! {
    /// A Zotero collection, serialized identically to the Zotero API response.
    pub struct Collection(zotero_web::types::Collection);
}

contract_dto! {
    /// A Zotero tag, serialized identically to the Zotero API response.
    pub struct Tag(zotero_web::types::Tag);
}

contract_dto! {
    /// Full-text content for an attachment, serialized identically to the
    /// Zotero API full-text response.
    pub struct FulltextContent(zotero_web::types::FulltextContent);
}

/// A partial failure for a single item or operation.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PartialFailure {
    /// The target identifier (item key, collection key, etc.).
    pub target: String,
    /// Human-readable error message.
    pub message: String,
    /// Whether the caller may retry this operation.
    pub retryable: bool,
}

/// An item with optional expansions (notes, attachments, fulltext).
///
/// The base item is always present. Expansion fields are populated only when
/// the corresponding `include` flag was set in the request.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ItemBundle {
    /// The base Zotero item.
    #[serde(flatten)]
    pub item: Item,
    /// Child notes, if `include.notes` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<Item>>,
    /// Child attachments, if `include.attachments` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Item>>,
    /// Full-text content, if `include.fulltext` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fulltext: Option<FulltextContent>,
}

/// Full-text retrieval mode for `zotero_get_items`.
///
/// Controls how much full-text content is returned when `include.fulltext`
/// is set to a non-`none` value.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FulltextMode {
    /// Skip full-text retrieval (default).
    #[default]
    None,
    /// Return a short excerpt (first 500 chars) of the full text.
    Excerpt,
    /// Return the complete full-text content.
    Full,
}

/// How to select an attachment when targeting via parent item.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentSelectionMode {
    /// First attachment (default).
    #[default]
    FirstAttachment,
    /// First PDF attachment.
    FirstPdf,
}

// =========================================================================
// Write contracts
// =========================================================================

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
#[derive(Debug, Clone, Serialize, JsonSchema)]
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

// =========================================================================
// Write operation contracts
// =========================================================================
//
// These are the concrete domain contracts for discriminated batch write
// operations. They used to live in the MCP layer; owning them here decouples
// the Zotero service from MCP request models. The MCP layer re-uses the same
// types as its tool input schemas (serialization is identical).

/// Common write options for batch operations.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteOptions {
    /// If true, stop on first error and discard remaining operations.
    ///
    /// The Zotero web API does not support multi-object transactions, so true
    /// atomicity (all-or-nothing rollback) is impossible. `atomic` is the
    /// practical equivalent: stop on first error so the caller knows exactly
    /// which operations were applied and which were not attempted.
    #[serde(default)]
    pub atomic: bool,
    /// If true, validate operations but do not execute them.
    #[serde(default)]
    pub dry_run: bool,
    /// Forward this library version as `If-Unmodified-Since-Version` for
    /// library-wide optimistic concurrency on create operations.
    pub expected_library_version: Option<i64>,
}

/// A relation reference for write operations.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    pub predicate: String,
    pub target: String,
}

/// Field-level patch changes for items.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PatchChanges {
    /// JSON merge patch applied to the item.
    pub fields: serde_json::Value,
}

/// Discriminated batch operation for `zotero_write_items`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ItemOperation {
    CreateItem {
        item: serde_json::Value,
    },
    PatchItem {
        item_key: String,
        expected_version: i64,
        changes: PatchChanges,
    },
    TrashItem {
        item_key: String,
        expected_version: i64,
    },
    CreateNote {
        parent_item_key: String,
        note_html: String,
    },
    PatchNote {
        note_key: String,
        expected_version: i64,
        note_html: String,
    },
    UpdateTags {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<String>>,
        remove: Option<Vec<String>>,
        set: Option<Vec<String>>,
    },
    UpdateRelations {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<Relation>>,
        remove: Option<Vec<Relation>>,
    },
    UpdateCollections {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<String>>,
        remove: Option<Vec<String>>,
        set: Option<Vec<String>>,
    },
}

/// Discriminated batch operation for `zotero_write_collections`.
#[allow(dead_code)]
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CollectionOperation {
    CreateCollection {
        name: String,
        parent_collection_key: Option<String>,
    },
    RenameCollection {
        collection_key: String,
        expected_version: i64,
        name: String,
    },
    ReparentCollection {
        collection_key: String,
        expected_version: i64,
        parent_collection_key: Option<String>,
    },
    TrashCollection {
        collection_key: String,
        expected_version: i64,
    },
}

/// Discriminated batch operation for `zotero_write_attachments`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AttachmentOperation {
    AttachFile {
        parent_item_key: String,
        /// Host-local absolute path to the file to upload.
        file_path: String,
        #[serde(default)]
        title: Option<String>,
    },
    ReplaceFile {
        attachment_key: String,
        expected_version: i64,
        /// Host-local absolute path to the replacement file.
        file_path: String,
    },
    TrashAttachment {
        attachment_key: String,
        expected_version: i64,
    },
}

// =========================================================================
// Read option contracts
// =========================================================================

/// Parameters for an advanced item search (domain read option).
#[derive(Debug, Clone)]
pub(crate) struct SearchParams<'a> {
    /// Free-text search query (Zotero `q` parameter).
    pub query: &'a str,
    /// Query mode (`titleCreatorYear`, `everything`, etc.) when `query` is set.
    pub qmode: Option<&'a str>,
    /// Restrict results to items in these collections (uses the first, if any,
    /// as the collection-scoped endpoint).
    pub collection_keys: &'a [String],
    /// Tags that must ALL be present on a result.
    pub tags_all: &'a [String],
    /// Tags where ANY one present on a result qualifies it.
    pub tags_any: &'a [String],
    /// Restrict results to these item types.
    pub item_types: &'a [String],
    /// Include trashed items in the results.
    pub include_trashed: bool,
    /// Sort field for results.
    pub sort_field: Option<&'a str>,
    /// Sort direction (`asc` or `desc`) for results.
    pub sort_direction: Option<&'a str>,
    /// Maximum number of results to return (clamped to the API page-size
    /// bounds).
    pub limit: Option<usize>,
    /// Opaque cursor to resume a previous page (base64-encoded offset).
    pub cursor: Option<&'a str>,
}

/// Parameters for a paginated collection listing (domain read option).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct CollectionListParams<'a> {
    /// List only the sub-collections of this collection, when set.
    pub root_collection_key: Option<&'a str>,
    /// Include trashed collections in the results.
    pub include_trashed: bool,
    /// Maximum number of results to return.
    pub limit: Option<usize>,
    /// Opaque cursor to resume a previous page.
    pub cursor: Option<&'a str>,
}

/// Parameters for a paginated tag listing (domain read option).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct TagListParams<'a> {
    /// Prefix filter applied to tag names (Zotero `q` parameter).
    pub prefix: Option<&'a str>,
    /// List only the tags of this collection, when set.
    pub collection_key: Option<&'a str>,
    /// Restrict to tags used by this item type, when set.
    pub item_type: Option<&'a str>,
    /// Maximum number of results to return.
    pub limit: Option<usize>,
    /// Opaque cursor to resume a previous page.
    pub cursor: Option<&'a str>,
}

// =========================================================================
// Helper functions shared across the zotero module (cursor, library id, errors)
// =========================================================================

/// Encodes a pagination offset as an opaque base64 cursor.
pub(crate) fn encode_cursor(offset: u64) -> String {
    crate::zotero::service::encode_cursor(offset)
}

/// Decodes an opaque base64 cursor back to a `u64` offset.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    crate::zotero::service::decode_cursor(cursor)
}

/// Parses a library ID string into an `i64`.
pub(crate) fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    crate::zotero::service::parse_library_id(s)
}

/// Maps a progenitor error to a [`ZoteroApiError`].
pub(crate) fn map_progenitor_error(e: zotero_web::Error<()>) -> ZoteroApiError {
    crate::zotero::service::map_progenitor_error(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::zotero::service::generate_write_token;

    // --- cursor helpers ---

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
        use base64::Engine as _;
        let bad = base64::engine::general_purpose::STANDARD.encode([0xFF, 0xFE]);
        assert!(decode_cursor(Some(&bad)).is_err());
    }

    #[test]
    fn cursor_not_a_number() {
        use base64::Engine as _;
        let cursor = base64::engine::general_purpose::STANDARD.encode("not-a-number");
        assert!(decode_cursor(Some(&cursor)).is_err());
    }

    // --- write token helpers ---

    #[test]
    fn write_token_is_32_chars() {
        let token = generate_write_token();
        assert_eq!(token.len(), 32, "write token must be exactly 32 characters");
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()), "write token must be hex");
    }

    #[test]
    fn write_tokens_differ_across_calls() {
        let t1 = generate_write_token();
        std::thread::sleep(std::time::Duration::from_nanos(100));
        let t2 = generate_write_token();
        assert_ne!(t1, t2, "consecutive write tokens should differ");
    }

    // --- WriteError ---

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

    #[test]
    fn write_error_conflict_carries_all_structured_fields() {
        let e = WriteError::Conflict {
            item_key: "KEY5678".into(),
            expected_version: 42,
            server_version: Some(50),
        };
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
        assert!(msg.contains("ABCD1234"));
        assert!(msg.contains("10"));
    }

    #[test]
    fn write_error_conflict_can_be_matched_by_callers() {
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

    // --- WriteResult ---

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

    // --- WriteOutcome ---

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
        assert_eq!(outcome.status, WriteOutcomeStatus::Error);
        assert!(outcome.conflict.is_none());
    }
}
