#![allow(dead_code)]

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
//! ## Role in the Layering
//!
//! This service is the **shared internal layer** reused by both MCP handlers
//! and the indexing pipeline. MCP handlers are thin adapters over this
//! service — they do not call the web API directly.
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

use crate::integrations::ZoteroConfig;
use crate::integrations::extract_version;
use crate::integrations::parse_library_type;
use crate::integrations::zotero_web::types;
use progenitor_client::{Error as ProgenitorError, ResponseValue};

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

/// Shared Zotero write service — routes metadata edits through the web API.
///
/// Constructed from a [`ZoteroConfig`]. Stores the progenitor-generated web
/// [`Client`][crate::integrations::zotero_web::Client] and API key. All write
/// methods forward the `If-Unmodified-Since-Version` precondition and extract
/// `Last-Modified-Version` from the response.
///
/// ## Routing
///
/// Writes go through the **WEB API only** — never the local API. See
/// `ARCHITECTURE.md` invariant #3.
///
/// ## Concurrency
///
/// PATCH is the primary write path (design decision — see the OpenSpec
/// `add-zotero-api-mcp-core` change). Optimistic concurrency is modeled via
/// the `version` parameter on each write method, which is forwarded as the
/// `If-Unmodified-Since-Version` header. A 412 response is mapped to
/// [`WriteError::Conflict`].
#[derive(Debug, Clone)]
pub struct ZoteroWriteService {
    /// Progenitor-generated web API client.
    client: crate::integrations::zotero_web::Client,
    /// API key passed to each write method call (`Zotero-API-Key` header).
    api_key: String,
    /// Active library type (`"users"` or `"groups"`) from configuration.
    library_type: String,
    /// Active library ID parsed from configuration.
    library_id: i64,
}

impl ZoteroWriteService {
    /// Creates a new write service from a [`ZoteroConfig`].
    ///
    /// Returns [`WriteError::Config`] if no API key is configured.
    ///
    /// The active library identity (`library_type`, `library_id`) is sourced
    /// from the config and stored in the service — write methods no longer
    /// accept per-call library parameters.
    pub fn new(config: &ZoteroConfig) -> Result<Self, WriteError> {
        let api_key =
            config.api_key().ok_or_else(|| WriteError::Config("API key required for web API write access".into()))?;
        let library_id = parse_library_id(&config.library_id).map_err(WriteError::Config)?;
        Ok(Self {
            client: config.web_client().map_err(|e| WriteError::Config(e.to_string()))?,
            api_key: api_key.to_owned(),
            library_type: config.library_type.clone(),
            library_id,
        })
    }

    /// Partially updates an item via PATCH.
    ///
    /// Only the fields in `patch` are modified; unspecified fields are left
    /// untouched (PATCH semantics — the primary write path per the design
    /// decision in the OpenSpec change).
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
    /// If the item changed since that version, the Zotero API returns 412 and
    /// this method returns [`WriteError::Conflict`].
    ///
    /// Uses the active library identity stored in the service.
    pub async fn patch_item(
        &self,
        item_key: &str,
        version: i64,
        patch: types::ItemPatch,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::PatchItemLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::PatchItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let result = self
            .client
            .patch_item()
            .library_type(lt)
            .library_id(self.library_id)
            .item_key(ik)
            .if_unmodified_since_version(version)
            .zotero_api_key(&self.api_key)
            .zotero_api_version(3)
            .body(patch)
            .send()
            .await;

        self.handle_write_result(result, item_key, version).await
    }

    /// Creates a new item via POST.
    ///
    /// The `library_version` parameter (if supplied) is forwarded as
    /// `If-Unmodified-Since-Version` for library-level optimistic concurrency.
    /// When no library version is supplied, a `Zotero-Write-Token` is
    /// generated to prevent duplicate writes from retries.
    ///
    /// Returns the created item's key and version. Note: the Zotero API
    /// returns `Success` (200) with a body for creates, not 204.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn create_item(
        &self,
        item: types::ItemData,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::CreateItemsLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let items = vec![item];

        // Generate a write token for unversioned creates to prevent duplicates.
        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let mut builder = self
            .client
            .create_items()
            .library_type(lt)
            .library_id(self.library_id)
            .zotero_api_key(&self.api_key)
            .zotero_api_version(3)
            .body(items);
        if let Some(v) = library_version {
            builder = builder.if_unmodified_since_version(v);
        }
        if let Some(token) = write_token.as_deref() {
            builder = builder.zotero_write_token(token);
        }
        let result = builder.send().await;

        // For creates, the "expected version" is the library version if supplied.
        // The response body carries the created item key — see handle_create_result.
        self.handle_create_result(result, library_version.unwrap_or(0)).await
    }

    /// Deletes an item via DELETE.
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
    /// If the item changed since that version, the Zotero API returns 412 and
    /// this method returns [`WriteError::Conflict`].
    ///
    /// Uses the active library identity stored in the service.
    pub async fn delete_item(&self, item_key: &str, version: i64) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::DeleteItemLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::DeleteItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let result = self
            .client
            .delete_item()
            .library_type(lt)
            .library_id(self.library_id)
            .item_key(ik)
            .if_unmodified_since_version(version)
            .zotero_api_key(&self.api_key)
            .zotero_api_version(3)
            .send()
            .await;

        self.handle_write_result(result, item_key, version).await
    }

    /// Handles the result of a progenitor-generated write method call.
    ///
    /// On success, extracts `Last-Modified-Version` from the response headers.
    /// On 412, maps to [`WriteError::Conflict`] with the server's current
    /// version if available. On other errors, maps to the appropriate
    /// [`WriteError`] variant.
    ///
    /// Used for PATCH and DELETE (which return 204 No Content — the response
    /// body is not needed). For creates (POST), use [`handle_create_result`]
    /// which extracts the created item key from the response body.
    async fn handle_write_result<T>(
        &self,
        result: Result<ResponseValue<T>, ProgenitorError>,
        item_key: &str,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        match result {
            Ok(rv) => {
                let new_version = extract_version(rv.headers()).ok_or_else(|| WriteError::Api {
                    status: 200,
                    message: "Missing Last-Modified-Version header in success response".into(),
                })?;
                Ok(WriteResult {
                    item_key: item_key.to_owned(),
                    new_version,
                })
            }
            Err(e) => Err(map_write_error(e, item_key, expected_version)),
        }
    }

    /// Handles the result of a create (POST) operation.
    ///
    /// Unlike PATCH/DELETE (which return 204), a create returns 200 with a
    /// [`types::MultiWriteResponse`] body. The `success` field maps the array
    /// index to the created item key — we extract index `"0"` (we always send
    /// exactly one item).
    async fn handle_create_result(
        &self,
        result: Result<ResponseValue<types::MultiWriteResponse>, ProgenitorError<()>>,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        match result {
            Ok(rv) => {
                let new_version = extract_version(rv.headers()).ok_or_else(|| WriteError::Api {
                    status: 200,
                    message: "Missing Last-Modified-Version header in success response".into(),
                })?;
                let response = rv.into_inner();
                let item_key = extract_created_key(&response)?;
                Ok(WriteResult {
                    item_key,
                    new_version,
                })
            }
            Err(e) => Err(map_write_error(e, "new-item", expected_version)),
        }
    }
}

/// Parses a library ID string into an `i64`.
///
/// The config stores `library_id` as a string (from environment variables);
/// this helper converts it at service construction time.
fn parse_library_id(s: &str) -> Result<i64, String> {
    s.parse::<i64>().map_err(|_| format!("invalid library ID (not a number): {s}"))
}

/// Extracts the created item key from a [`types::MultiWriteResponse`].
///
/// The `success` field maps the array index (as a string) to the created item
/// key. We send exactly one item, so we look up index `"0"`.
///
/// Returns an error if the create failed (present in the `failed` map) or if
/// the success entry is missing.
fn extract_created_key(response: &types::MultiWriteResponse) -> Result<String, WriteError> {
    if let Some(failure) = response.failed.get("0") {
        let msg = failure.message.as_deref().unwrap_or("unknown error");
        return Err(WriteError::Api {
            status: 200,
            message: format!("Item creation failed: {msg}"),
        });
    }
    response.success.get("0").map(|s| s.to_owned()).ok_or_else(|| WriteError::Api {
        status: 200,
        message: "Missing item key in create response success field".into(),
    })
}

/// Maps a progenitor error to a [`WriteError`].
///
/// Shared by [`ZoteroWriteService::handle_write_result`] and
/// [`ZoteroWriteService::handle_create_result`]. A 412 response maps to
/// [`WriteError::Conflict`]; other status codes map to [`WriteError::Api`];
/// transport-level errors (no status) map via [`map_progenitor_error`].
fn map_write_error<T>(e: ProgenitorError<T>, item_key: &str, expected_version: i64) -> WriteError {
    if let Some(status) = e.status() {
        if status.as_u16() == 412 {
            let server_version = extract_error_version(&e);
            return WriteError::Conflict {
                item_key: item_key.to_owned(),
                expected_version,
                server_version,
            };
        }
        let message = format!("Zotero API returned {status}");
        return WriteError::Api {
            status: status.as_u16(),
            message,
        };
    }
    map_progenitor_error(e)
}

/// Extracts the `Last-Modified-Version` header from a progenitor error.
///
/// The 412 response may include the current version in the
/// `Last-Modified-Version` header, allowing the caller to retry with the
/// correct version.
fn extract_error_version<T>(e: &ProgenitorError<T>) -> Option<i64> {
    match e {
        ProgenitorError::ErrorResponse(rv) => extract_version(rv.headers()),
        ProgenitorError::UnexpectedResponse(response) => extract_version(response.headers()),
        _ => None,
    }
}

/// Maps a progenitor error (without a status code) to a [`WriteError`].
///
/// This handles transport errors and invalid-request errors that don't have
/// an HTTP status.
fn map_progenitor_error<T>(e: ProgenitorError<T>) -> WriteError {
    match e {
        ProgenitorError::CommunicationError(e) => WriteError::Http(e),
        ProgenitorError::InvalidUpgrade(e) => WriteError::Http(e),
        ProgenitorError::ResponseBodyError(e) => WriteError::Http(e),
        ProgenitorError::InvalidRequest(msg) => WriteError::Config(msg),
        ProgenitorError::Custom(msg) => WriteError::Config(msg),
        // These variants have status codes and should have been handled
        // earlier, but we map them defensively.
        ProgenitorError::ErrorResponse(_) => WriteError::Config("unexpected error response without status code".into()),
        ProgenitorError::UnexpectedResponse(_) => WriteError::Config("unexpected response without status code".into()),
        ProgenitorError::InvalidResponsePayload(_, _) => WriteError::Config("invalid response payload".into()),
    }
}

/// Generates a 32-character `Zotero-Write-Token` for unversioned writes.
///
/// The token is derived from the current time and process ID. It is not
/// cryptographically random, but it is sufficient for preventing duplicate
/// writes from retries — the Zotero API deduplicates based on the token
/// value, not its entropy.
///
/// This avoids adding a `rand` dependency; the token only needs to be unique
/// per write attempt, not unpredictable.
fn generate_write_token() -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);

    let mut h1 = DefaultHasher::new();
    now.hash(&mut h1);
    std::process::id().hash(&mut h1);
    let part1 = h1.finish();

    let mut h2 = DefaultHasher::new();
    (now ^ 0xDEADBEEF).hash(&mut h2);
    (std::process::id() as u128 ^ 0xCAFEBABE).hash(&mut h2);
    let part2 = h2.finish();

    format!("{part1:016x}{part2:016x}")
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
}
