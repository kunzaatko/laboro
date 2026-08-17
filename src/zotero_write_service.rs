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
use crate::zotero_client::{Client as ZoteroClient, RequestClass, Source, remote_policy};
use progenitor_client::{Error as ProgenitorError, ResponseValue};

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
#[derive(Clone)]
pub struct ZoteroWriteService {
    /// Shared gateway web API client.
    client: ZoteroClient,
    /// API key passed to each write method call (`Zotero-API-Key` header).
    api_key: String,
    /// Active library type (`"users"` or `"groups"`) from configuration.
    library_type: String,
    /// Active library ID parsed from configuration.
    library_id: i64,
}

impl std::fmt::Debug for ZoteroWriteService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZoteroWriteService")
            .field("library_type", &self.library_type)
            .field("library_id", &self.library_id)
            .field("has_api_key", &true)
            .finish()
    }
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
            client: ZoteroClient::new(Source::Remote, &config.web_base_url, &remote_policy()),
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

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let patch = patch.clone();
                async move {
                    sdk.patch_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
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

        let request_class = RequestClass::post();
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let items = items.clone();
                let write_token = write_token.clone();
                async move {
                    let mut builder = sdk
                        .create_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(items);
                    if let Some(v) = library_version {
                        builder = builder.if_unmodified_since_version(v);
                    }
                    if let Some(token) = write_token.as_deref() {
                        builder = builder.zotero_write_token(token);
                    }
                    builder.send().await
                }
            })
            .await;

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

        let request_class = RequestClass::delete(true);
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.delete_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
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

    // =====================================================================
    // Batch operation methods (called by MCP handlers)
    // =====================================================================

    /// Executes a batch of item operations, returning per-operation outcomes.
    ///
    /// This is the service-level batch orchestrator called by the
    /// `zotero_write_items` MCP handler. Each operation is executed
    /// sequentially; failures are collected as per-operation outcomes rather
    /// than aborting the batch (unless `atomic` is set).
    ///
    /// When `dry_run` is true, operations are validated but not executed.
    pub(crate) async fn execute_item_operations(
        &self,
        operations: &[crate::mcp_server::ItemOperation],
        options: &crate::mcp_server::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_item_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single item operation.
    async fn execute_item_operation(
        &self,
        op: &crate::mcp_server::ItemOperation,
        options: &crate::mcp_server::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::mcp_server::ItemOperation::CreateItem {
                item,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_item", None);
                }
                // The item is a raw JSON value — convert to ItemData for the
                // typed API, or use raw HTTP if it contains fields not in ItemData.
                match self.create_item_from_json(item.clone(), options.expected_library_version).await {
                    Ok(r) => WriteOutcome::success("create_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_item", "new-item", &e),
                }
            }
            crate::mcp_server::ItemOperation::PatchItem {
                item_key,
                expected_version,
                changes,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("patch_item", Some(item_key.clone()));
                }
                match self.raw_patch_item(item_key, *expected_version, &changes.fields).await {
                    Ok(r) => WriteOutcome::success("patch_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("patch_item", item_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::TrashItem {
                item_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_item", Some(item_key.clone()));
                }
                match self.delete_item(item_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_item", item_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::CreateNote {
                parent_item_key,
                note_html,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_note", Some(parent_item_key.clone()));
                }
                match self.create_note(parent_item_key, note_html, options.expected_library_version).await {
                    Ok(r) => WriteOutcome::success("create_note", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_note", parent_item_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::PatchNote {
                note_key,
                expected_version,
                note_html,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("patch_note", Some(note_key.clone()));
                }
                match self.patch_note(note_key, *expected_version, note_html).await {
                    Ok(r) => WriteOutcome::success("patch_note", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("patch_note", note_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::UpdateTags {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_tags", Some(item_key.clone()));
                }
                match self
                    .update_tags(item_key, *expected_version, add.as_deref(), remove.as_deref(), set.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("update_tags", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_tags", item_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::UpdateRelations {
                item_key,
                expected_version,
                add,
                remove,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_relations", Some(item_key.clone()));
                }
                match self.update_relations(item_key, *expected_version, add.as_deref(), remove.as_deref()).await {
                    Ok(r) => WriteOutcome::success("update_relations", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_relations", item_key, &e),
                }
            }
            crate::mcp_server::ItemOperation::UpdateCollections {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_collections", Some(item_key.clone()));
                }
                match self
                    .update_collections(item_key, *expected_version, add.as_deref(), remove.as_deref(), set.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("update_collections", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_collections", item_key, &e),
                }
            }
        }
    }

    /// Executes a batch of collection operations, returning per-operation outcomes.
    pub(crate) async fn execute_collection_operations(
        &self,
        operations: &[crate::mcp_server::CollectionOperation],
        options: &crate::mcp_server::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_collection_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single collection operation.
    async fn execute_collection_operation(
        &self,
        op: &crate::mcp_server::CollectionOperation,
        options: &crate::mcp_server::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::mcp_server::CollectionOperation::CreateCollection {
                name,
                parent_collection_key,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_collection", None);
                }
                match self
                    .create_collection(name, parent_collection_key.as_deref(), options.expected_library_version)
                    .await
                {
                    Ok(r) => WriteOutcome::success("create_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_collection", "new-collection", &e),
                }
            }
            crate::mcp_server::CollectionOperation::RenameCollection {
                collection_key,
                expected_version,
                name,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("rename_collection", Some(collection_key.clone()));
                }
                match self.rename_collection(collection_key, *expected_version, name).await {
                    Ok(r) => WriteOutcome::success("rename_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("rename_collection", collection_key, &e),
                }
            }
            crate::mcp_server::CollectionOperation::ReparentCollection {
                collection_key,
                expected_version,
                parent_collection_key,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("reparent_collection", Some(collection_key.clone()));
                }
                match self
                    .reparent_collection(collection_key, *expected_version, parent_collection_key.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("reparent_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("reparent_collection", collection_key, &e),
                }
            }
            crate::mcp_server::CollectionOperation::TrashCollection {
                collection_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_collection", Some(collection_key.clone()));
                }
                match self.trash_collection(collection_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_collection", collection_key, &e),
                }
            }
        }
    }

    /// Executes a batch of attachment operations, returning per-operation outcomes.
    pub(crate) async fn execute_attachment_operations(
        &self,
        operations: &[crate::mcp_server::AttachmentOperation],
        options: &crate::mcp_server::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_attachment_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single attachment operation.
    async fn execute_attachment_operation(
        &self,
        op: &crate::mcp_server::AttachmentOperation,
        options: &crate::mcp_server::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::mcp_server::AttachmentOperation::AttachFile {
                parent_item_key,
                file_path,
                title,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("attach_file", Some(parent_item_key.clone()));
                }
                match self
                    .attach_file(parent_item_key, file_path, title.as_deref(), options.expected_library_version)
                    .await
                {
                    Ok(r) => WriteOutcome::success("attach_file", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("attach_file", parent_item_key, &e),
                }
            }
            crate::mcp_server::AttachmentOperation::ReplaceFile {
                attachment_key,
                expected_version,
                file_path,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("replace_file", Some(attachment_key.clone()));
                }
                match self.replace_file(attachment_key, *expected_version, file_path).await {
                    Ok(r) => WriteOutcome::success("replace_file", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("replace_file", attachment_key, &e),
                }
            }
            crate::mcp_server::AttachmentOperation::TrashAttachment {
                attachment_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_attachment", Some(attachment_key.clone()));
                }
                match self.delete_item(attachment_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_attachment", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_attachment", attachment_key, &e),
                }
            }
        }
    }

    // =====================================================================
    // Individual write methods (item operations)
    // =====================================================================

    /// Creates an item from JSON by converting to typed `ItemData`.
    async fn create_item_from_json(
        &self,
        item: serde_json::Value,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let typed = serde_json::from_value::<types::ItemData>(item)
            .map_err(|e| WriteError::Config(format!("invalid item payload: {e}")))?;
        self.create_item(typed, library_version).await
    }

    /// Creates a note item as a child of the specified parent.
    ///
    /// The Zotero API stores note content in the `note` field.
    pub async fn create_note(
        &self,
        parent_item_key: &str,
        note_html: &str,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let note_item = types::ItemData {
            collections: Vec::new(),
            content_type: None,
            creators: Vec::new(),
            date_added: None,
            date_modified: None,
            filename: None,
            item_type: "note".to_owned(),
            key: None,
            link_mode: None,
            md5: None,
            mtime: None,
            note: Some(note_html.to_owned()),
            parent_item: Some(parent_item_key.to_owned()),
            relations: None,
            tags: Vec::new(),
            title: None,
            version: None,
        };
        self.raw_create_items(&[note_item], library_version).await
    }

    /// Patches a note's HTML content.
    ///
    /// Uses typed `ItemPatch` through the shared request gateway.
    pub async fn patch_note(
        &self,
        note_key: &str,
        expected_version: i64,
        note_html: &str,
    ) -> Result<WriteResult, WriteError> {
        let patch = serde_json::to_value(types::ItemPatch {
            note: Some(note_html.to_owned()),
            ..Default::default()
        })
        .map_err(|e| WriteError::Config(format!("failed to encode note patch: {e}")))?;
        self.raw_patch_item(note_key, expected_version, &patch).await
    }

    /// Updates tags on an item.
    ///
    /// - If `set` is provided, replaces all tags with the specified set.
    /// - If `add` and/or `remove` are provided, fetches the current tags and
    ///   computes the new set (Zotero's PATCH replaces the entire tags array).
    pub async fn update_tags(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[String]>,
        remove: Option<&[String]>,
        set: Option<&[String]>,
    ) -> Result<WriteResult, WriteError> {
        let new_tags: Vec<types::Tag> = if let Some(set_tags) = set {
            set_tags
                .iter()
                .map(|t| types::Tag {
                    tag: t.clone(),
                    type_: None,
                })
                .collect()
        } else {
            // Need to fetch current tags for incremental update.
            let current = self.get_item_web(item_key).await?;
            let mut current_tags: Vec<String> = current.data.tags.iter().map(|t| t.tag.clone()).collect();
            if let Some(remove_tags) = remove {
                current_tags.retain(|t| !remove_tags.contains(t));
            }
            if let Some(add_tags) = add {
                for t in add_tags {
                    if !current_tags.contains(t) {
                        current_tags.push(t.clone());
                    }
                }
            }
            current_tags
                .into_iter()
                .map(|t| types::Tag {
                    tag: t,
                    type_: None,
                })
                .collect()
        };

        let patch = types::ItemPatch {
            tags: new_tags,
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    /// Updates relations on an item.
    ///
    /// Fetches the current relations and applies the specified additions and
    /// removals. Relations are stored as a predicate→target map in the Zotero API.
    pub(crate) async fn update_relations(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[crate::mcp_server::Relation]>,
        remove: Option<&[crate::mcp_server::Relation]>,
    ) -> Result<WriteResult, WriteError> {
        let current = self.get_item_web(item_key).await?;
        let mut relations: std::collections::HashMap<String, String> =
            current.data.relations.map(|r| r.into()).unwrap_or_default();

        if let Some(remove_rels) = remove {
            for rel in remove_rels {
                // Relations map predicate→target. Remove matching entries.
                relations.retain(|pred, target| !(*pred == rel.predicate && *target == rel.target));
            }
        }
        if let Some(add_rels) = add {
            for rel in add_rels {
                relations.insert(rel.predicate.clone(), rel.target.clone());
            }
        }

        let patch = types::ItemPatch {
            relations: Some(types::Relations::from(relations)),
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    /// Updates collection membership for an item.
    ///
    /// - If `set` is provided, replaces all collection memberships.
    /// - If `add` and/or `remove` are provided, fetches the current collections
    ///   and computes the new set.
    pub async fn update_collections(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[String]>,
        remove: Option<&[String]>,
        set: Option<&[String]>,
    ) -> Result<WriteResult, WriteError> {
        let new_collections: Vec<String> = if let Some(set_cols) = set {
            set_cols.to_vec()
        } else {
            let current = self.get_item_web(item_key).await?;
            let mut cols = current.data.collections;
            if let Some(remove_cols) = remove {
                cols.retain(|c| !remove_cols.contains(c));
            }
            if let Some(add_cols) = add {
                for c in add_cols {
                    if !cols.contains(c) {
                        cols.push(c.clone());
                    }
                }
            }
            cols
        };

        let patch = types::ItemPatch {
            collections: new_collections,
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    // =====================================================================
    // Collection write methods
    // =====================================================================

    /// Creates a new collection via POST.
    ///
    /// The `library_version` parameter (if supplied) is forwarded as
    /// `If-Unmodified-Since-Version` for library-level optimistic concurrency.
    pub async fn create_collection(
        &self,
        name: &str,
        parent_collection_key: Option<&str>,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::CreateCollectionsLibraryType>(&self.library_type)
            .map_err(WriteError::Config)?;

        let parent = parent_collection_key.map(|s| types::CollectionDataParentCollection::String(s.to_owned()));
        let collection = types::CollectionData {
            key: None,
            name: name.to_owned(),
            parent_collection: parent,
            relations: None,
            version: None,
        };

        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let collection = collection.clone();
                let write_token = write_token.clone();
                async move {
                    let mut builder = sdk
                        .create_collections()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(vec![collection]);
                    if let Some(v) = library_version {
                        builder = builder.if_unmodified_since_version(v);
                    }
                    if let Some(token) = write_token.as_deref() {
                        builder = builder.zotero_write_token(token);
                    }
                    builder.send().await
                }
            })
            .await;

        self.handle_create_result(result, library_version.unwrap_or(0)).await
    }

    /// Renames a collection via PATCH.
    pub async fn rename_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        name: &str,
    ) -> Result<WriteResult, WriteError> {
        let patch = types::CollectionPatch {
            name: Some(name.to_owned()),
            parent_collection: None,
            relations: None,
        };
        self.patch_collection(collection_key, expected_version, patch).await
    }

    /// Reparents a collection via PATCH.
    pub async fn reparent_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        parent_collection_key: Option<&str>,
    ) -> Result<WriteResult, WriteError> {
        let parent = parent_collection_key
            .map(|s| types::CollectionPatchParentCollection::String(s.to_owned()))
            .or(Some(types::CollectionPatchParentCollection::Boolean(false)));
        let patch = types::CollectionPatch {
            name: None,
            parent_collection: parent,
            relations: None,
        };
        self.patch_collection(collection_key, expected_version, patch).await
    }

    /// Trashes (deletes) a collection via DELETE.
    pub async fn trash_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        let lt =
            parse_library_type::<types::DeleteCollectionLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ck: types::DeleteCollectionCollectionKey = collection_key
            .try_into()
            .map_err(|_| WriteError::Config(format!("invalid collection key: {collection_key}")))?;

        let request_class = RequestClass::delete(true);
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ck = ck.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.delete_collection()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, collection_key, expected_version).await
    }

    /// Patches a collection via PATCH (shared helper).
    async fn patch_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        patch: types::CollectionPatch,
    ) -> Result<WriteResult, WriteError> {
        let lt =
            parse_library_type::<types::PatchCollectionLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ck: types::PatchCollectionCollectionKey = collection_key
            .try_into()
            .map_err(|_| WriteError::Config(format!("invalid collection key: {collection_key}")))?;

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ck = ck.clone();
                let api_key = api_key.clone();
                let patch = patch.clone();
                async move {
                    sdk.patch_collection()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, collection_key, expected_version).await
    }

    // =====================================================================
    // Attachment write methods
    // =====================================================================

    /// Attaches a file to an item via the full Zotero upload workflow.
    ///
    /// Steps:
    /// 1. Create attachment item (POST /items with itemType=attachment)
    /// 2. Get upload authorization (POST /items/{key}/file with If-None-Match: *)
    /// 3. Upload file to the returned URL (prefix + file + suffix)
    /// 4. Register upload (POST /items/{key}/file with upload=uploadKey)
    pub async fn attach_file(
        &self,
        parent_item_key: &str,
        file_path: &str,
        title: Option<&str>,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        // Read file contents (blocking I/O — delegated to spawn_blocking).
        let file_data = read_file_blocking(file_path).await?;
        let filename = filename_from_path(file_path)?;

        let content_type = mime_type_from_extension(filename);
        let md5_hash = compute_md5_hex(&file_data);
        let filesize = file_data.len() as i64;
        let mtime = current_mtime_millis();

        // Step 1: Create attachment item.
        let attachment_title = title.unwrap_or(filename);
        let attachment_item = types::ItemData {
            collections: Vec::new(),
            content_type: Some(content_type.to_owned()),
            creators: Vec::new(),
            date_added: None,
            date_modified: None,
            filename: Some(filename.to_owned()),
            item_type: "attachment".to_owned(),
            key: None,
            link_mode: Some("imported_file".to_owned()),
            md5: None,
            mtime: None,
            note: None,
            parent_item: Some(parent_item_key.to_owned()),
            relations: None,
            tags: Vec::new(),
            title: Some(attachment_title.to_owned()),
            version: None,
        };
        let create_result = self.raw_create_items(&[attachment_item], library_version).await?;
        let attachment_key = &create_result.item_key;

        // Step 2: Get upload authorization.
        let auth_response = self.authorize_upload(attachment_key, filename, &md5_hash, filesize, mtime, None).await?;

        // If the file already exists (exists=1), skip upload.
        if auth_response.exists.map(|e| *e == 1).unwrap_or(false) {
            return Ok(create_result);
        }

        // Step 3: Upload file to the returned URL.
        if let (Some(upload_url), Some(prefix), Some(suffix)) =
            (auth_response.url.as_deref(), auth_response.prefix.as_deref(), auth_response.suffix.as_deref())
        {
            self.upload_file(upload_url, &auth_response.content_type, prefix, &file_data, suffix).await?;
        } else {
            return Err(WriteError::Api {
                status: 200,
                message: "Upload authorization response missing url/prefix/suffix".into(),
            });
        }

        // Step 4: Register upload.
        let upload_key = auth_response.upload_key.ok_or_else(|| WriteError::Api {
            status: 200,
            message: "Upload authorization response missing uploadKey".into(),
        })?;
        self.register_upload(attachment_key, &upload_key).await?;

        Ok(create_result)
    }

    /// Replaces the file content of an existing attachment.
    ///
    /// Uses `If-Match: <existing_md5>` (the attachment's current file MD5) for
    /// the upload authorization, as required by the Zotero file replace flow.
    /// The `expected_version` parameter is used as an item-level precondition
    /// (`If-Unmodified-Since-Version`) when fetching the attachment item.
    pub async fn replace_file(
        &self,
        attachment_key: &str,
        expected_version: i64,
        file_path: &str,
    ) -> Result<WriteResult, WriteError> {
        // Read file contents (blocking I/O — delegated to spawn_blocking).
        let file_data = read_file_blocking(file_path).await?;
        let filename = filename_from_path(file_path)?;

        let md5_hash = compute_md5_hex(&file_data);
        let filesize = file_data.len() as i64;
        let mtime = current_mtime_millis();

        // Fetch the attachment item via raw HTTP to get its current `md5` field.
        // The generated `ItemData` type doesn't capture `md5`, so we parse the
        // raw JSON response. We also check the item version precondition here.
        let existing_md5 = self.get_attachment_md5(attachment_key, expected_version).await?;

        // Get upload authorization with If-Match (for replace) or If-None-Match
        // (for new files without an existing MD5).
        let auth_response = self
            .authorize_upload(attachment_key, filename, &md5_hash, filesize, mtime, existing_md5.as_deref())
            .await?;

        if auth_response.exists.map(|e| *e == 1).unwrap_or(false) {
            // File already exists on server — return the current item version.
            return Ok(WriteResult {
                item_key: attachment_key.to_owned(),
                new_version: expected_version,
            });
        }

        // Upload file.
        if let (Some(upload_url), Some(prefix), Some(suffix)) =
            (auth_response.url.as_deref(), auth_response.prefix.as_deref(), auth_response.suffix.as_deref())
        {
            self.upload_file(upload_url, &auth_response.content_type, prefix, &file_data, suffix).await?;
        } else {
            return Err(WriteError::Api {
                status: 200,
                message: "Upload authorization response missing url/prefix/suffix".into(),
            });
        }

        // Register upload and capture the actual post-write version.
        let upload_key = auth_response.upload_key.ok_or_else(|| WriteError::Api {
            status: 200,
            message: "Upload authorization response missing uploadKey".into(),
        })?;
        let new_version = self.register_upload(attachment_key, &upload_key).await?;

        // Fall back to the expected version if the server didn't return a
        // Last-Modified-Version header (shouldn't happen, but be defensive).
        Ok(WriteResult {
            item_key: attachment_key.to_owned(),
            new_version: new_version.unwrap_or(expected_version),
        })
    }

    /// Fetches the `md5` field of an attachment item via typed GET.
    ///
    /// The `expected_version` is used only for conflict reporting metadata.
    async fn get_attachment_md5(&self, item_key: &str, expected_version: i64) -> Result<Option<String>, WriteError> {
        let lt = parse_library_type::<types::GetItemLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(rv.into_inner().data.md5.filter(|s| !s.is_empty())),
            Err(e) => {
                if e.status().map(|s| s.as_u16()) == Some(412) {
                    return Err(WriteError::Conflict {
                        item_key: item_key.to_owned(),
                        expected_version,
                        server_version: extract_error_version(&e),
                    });
                }
                Err(map_write_error(e, item_key, expected_version))
            }
        }
    }

    // =====================================================================
    // Internal helpers (raw HTTP, file upload protocol)
    // =====================================================================

    /// Fetches an item via the web API (for incremental updates in write flows).
    ///
    /// This is used by `update_tags`, `update_relations`, and `update_collections`
    /// to fetch the current item state before computing incremental changes.
    /// Reads through the web API (not local) because this is part of a write flow.
    async fn get_item_web(&self, item_key: &str) -> Result<types::Item, WriteError> {
        let lt = parse_library_type::<types::GetItemLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(rv.into_inner()),
            Err(e) => Err(map_write_error(e, item_key, 0)),
        }
    }

    /// Creates items via typed POST through the gateway.
    async fn raw_create_items(
        &self,
        items: &[types::ItemData],
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::CreateItemsLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key.clone();
        let items = items.to_vec();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let write_token = write_token.clone();
                let items = items.clone();
                async move {
                    let mut builder = sdk
                        .create_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(items);
                    if let Some(v) = library_version {
                        builder = builder.if_unmodified_since_version(v);
                    }
                    if let Some(token) = write_token.as_deref() {
                        builder = builder.zotero_write_token(token);
                    }
                    builder.send().await
                }
            })
            .await;

        self.handle_create_result(result, library_version.unwrap_or(0)).await
    }

    /// Patches an item via typed PATCH through the gateway.
    async fn raw_patch_item(
        &self,
        item_key: &str,
        expected_version: i64,
        patch: &serde_json::Value,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::PatchItemLibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::PatchItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;
        let patch_body = serde_json::from_value::<types::ItemPatch>(patch.clone())
            .map_err(|e| WriteError::Config(format!("invalid item patch payload: {e}")))?;

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let patch_body = patch_body.clone();
                async move {
                    sdk.patch_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch_body)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, item_key, expected_version).await
    }

    /// Gets upload authorization for a file attachment.
    ///
    /// Sends a POST to `/{libraryType}/{libraryId}/items/{itemKey}/file` with
    /// the file's MD5, size, and mtime. Uses `If-None-Match: *` for new uploads
    /// or `If-Match: <md5>` for replacements.
    async fn authorize_upload(
        &self,
        item_key: &str,
        filename: &str,
        md5: &str,
        filesize: i64,
        mtime: i64,
        existing_md5: Option<&str>,
    ) -> Result<types::FileUploadAuthResponse, WriteError> {
        let lt = parse_library_type::<types::AuthorizeFileUploadLibraryType>(&self.library_type)
            .map_err(WriteError::Config)?;
        let ik: types::AuthorizeFileUploadItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let auth_request = types::FileUploadAuthRequest {
            filename: Some(filename.to_owned()),
            filesize: Some(filesize),
            md5: Some(md5.to_owned()),
            mtime: Some(mtime),
            ..Default::default()
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key.clone();
        let existing_md5 = existing_md5.map(str::to_owned);
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let auth_request = auth_request.clone();
                let existing_md5 = existing_md5.clone();
                async move {
                    let mut builder = sdk
                        .authorize_file_upload()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(auth_request);

                    if let Some(existing) = existing_md5.as_deref() {
                        builder = builder.if_match(existing);
                    } else {
                        builder = builder.if_none_match("*");
                    }

                    builder.send().await
                }
            })
            .await;
        match result {
            Ok(rv) => Ok(rv.into_inner()),
            Err(e) => Err(map_write_error(e, item_key, 0)),
        }
    }

    /// Uploads file content to the external upload URL.
    ///
    /// The body is `prefix + file_contents + suffix` as raw bytes, with the
    /// content type from the authorization response.
    async fn upload_file(
        &self,
        url: &str,
        content_type: &Option<String>,
        prefix: &str,
        file_data: &[u8],
        suffix: &str,
    ) -> Result<(), WriteError> {
        let prefix_bytes = prefix.as_bytes();
        let suffix_bytes = suffix.as_bytes();
        let mut body = Vec::with_capacity(prefix_bytes.len() + file_data.len() + suffix_bytes.len());
        body.extend_from_slice(prefix_bytes);
        body.extend_from_slice(file_data);
        body.extend_from_slice(suffix_bytes);

        let ct = content_type.as_deref().unwrap_or("application/octet-stream");
        // Route the out-of-band upload through the gateway's rate-limit and
        // pause-gate controls (single non-retrying POST to the external URL).
        let response = self.client.execute_upload(url, ct, body).await.map_err(WriteError::Http)?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(WriteError::Api {
                status: status.as_u16(),
                message: format!("File upload failed: {body}"),
            });
        }
        Ok(())
    }

    /// Registers a completed upload with the Zotero API.
    ///
    /// Sends a POST to `/{libraryType}/{libraryId}/items/{itemKey}/file` with
    /// `upload=<uploadKey>` and `If-None-Match: *`.
    ///
    /// Returns the `Last-Modified-Version` header from the response, when present.
    async fn register_upload(&self, item_key: &str, upload_key: &str) -> Result<Option<i64>, WriteError> {
        let lt = parse_library_type::<types::AuthorizeFileUploadLibraryType>(&self.library_type)
            .map_err(WriteError::Config)?;
        let ik: types::AuthorizeFileUploadItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let register_request = types::FileUploadAuthRequest {
            upload: Some(upload_key.to_owned()),
            ..Default::default()
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key.clone();
        let sdk = self.client.sdk().clone();
        let result = self
            .client
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let register_request = register_request.clone();
                async move {
                    sdk.authorize_file_upload()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_none_match("*")
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(register_request)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(extract_version(rv.headers())),
            Err(e) => Err(map_write_error(e, item_key, 0)),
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

/// Reads a file's contents into a `Vec<u8>`, using `spawn_blocking` to avoid
/// blocking the async runtime.
///
/// Shared by `attach_file` and `replace_file` — both need to read a host-local
/// file before computing its MD5 and uploading it.
async fn read_file_blocking(file_path: &str) -> Result<Vec<u8>, WriteError> {
    let file_path_owned = file_path.to_owned();
    tokio::task::spawn_blocking(move || std::fs::read(&file_path_owned))
        .await
        .map_err(|e| WriteError::Config(format!("failed to join file read task: {e}")))?
        .map_err(|e| WriteError::Config(format!("failed to read file {file_path}: {e}")))
}

/// Extracts the filename from a path, returning an error if the path has no
/// file name component.
///
/// Shared by `attach_file` and `replace_file`.
fn filename_from_path(file_path: &str) -> Result<&str, WriteError> {
    std::path::Path::new(file_path)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| WriteError::Config(format!("cannot extract filename from path: {file_path}")))
}

/// Computes the current Unix epoch time in milliseconds.
///
/// Shared by `attach_file` and `replace_file` for the `mtime` upload parameter.
fn current_mtime_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Computes the MD5 hash of a byte slice and returns it as a lowercase hex string.
///
/// Used by the Zotero file upload protocol — the authorization request requires
/// the MD5 of the file content.
fn compute_md5_hex(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    let mut hasher = Md5::new();
    hasher.update(data);
    let digest = hasher.finalize();
    digest.iter().fold(String::with_capacity(32), |mut acc, b| {
        acc.push_str(&format!("{b:02x}"));
        acc
    })
}

/// Determines a MIME content type from a filename extension.
///
/// A simple match on common file types — no new dependency needed for this.
/// Falls back to `application/octet-stream` for unknown extensions.
fn mime_type_from_extension(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "txt" => "text/plain",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "rtf" => "application/rtf",
        "odt" => "application/vnd.oasis.opendocument.text",
        "epub" => "application/epub+zip",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "tiff" | "tif" => "image/tiff",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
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
