//! MCP tool surface and request/response models.
//!
//! This module owns the public MCP boundary. It adapts shared services to the
//! tool surface and must not contain Zotero, Qdrant, or MinerU internals.
//!
//! ## Thin Adapter Rule (ARCHITECTURE.md invariant #1)
//!
//! Every tool handler in this module is a thin adapter: it parses typed
//! parameters, delegates to [`ZoteroReadService`] (reads, local API) or
//! [`ZoteroWriteService`] (writes, web API), and wraps the result into a
//! structured MCP response. No business logic lives here — the `index`
//! subcommand reuses the same services without going through MCP.
//!
//! ## Version Context (spec requirement)
//!
//! Read responses preserve the Zotero `Last-Modified-Version` header by
//! including the `library_version` field in each structured response. This
//! allows callers to forward the version as `If-Unmodified-Since-Version` on
//! subsequent writes.
//!
//! ## Write Semantics (spec requirement)
//!
//! Write tool handlers (`zotero_patch_item`, `zotero_create_item`,
//! `zotero_delete_item`) route through [`ZoteroWriteService`] (web API only).
//! They forward the `If-Unmodified-Since-Version` precondition and surface the
//! updated version from `Last-Modified-Version` on success. On 412, a
//! structured [`ConflictResponse`] is returned in the MCP error's `data` field.
//!
//! ## Native vs Semantic Search (invariant #8)
//!
//! [`zotero_search_items`] performs Zotero-native metadata search only. It
//! does not consult the semantic vector backend — that is a separate
//! capability.

use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, model::*, schemars, tool, tool_router};

use crate::integrations::ZoteroApiError;
use crate::integrations::ZoteroConfig;
use crate::integrations::zotero_web::types;
use crate::zotero_read_service::{ReadError, ZoteroReadService};
use crate::zotero_write_service::{WriteError, WriteResult, ZoteroWriteService};

// --- Shared response models ---

/// Common envelope for read responses that carry Zotero version context.
///
/// Every MCP read tool returns its payload wrapped in a type that includes the
/// `library_version` from the `Last-Modified-Version` response header. This
/// satisfies the spec requirement: "Read responses SHALL preserve Zotero
/// version context."
#[derive(Debug, Clone, serde::Serialize)]
struct VersionedEnvelope<T: serde::Serialize> {
    /// The response payload.
    data: T,
    /// The Zotero library version from the `Last-Modified-Version` header.
    /// Forward this as `If-Unmodified-Since-Version` on subsequent writes.
    library_version: Option<i64>,
}

// --- Tool parameter structs ---

/// Parameters for retrieving a single item by key.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct GetItemParams {
    #[schemars(description = "Zotero item key (e.g. ABCD2345)")]
    item_key: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (numeric user ID or group ID; use 0 for the local API)")]
    library_id: String,
}

/// Parameters for retrieving child items of a parent.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct GetItemChildrenParams {
    #[schemars(description = "Parent Zotero item key")]
    item_key: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (use 0 for the local API)")]
    library_id: String,
}

/// Parameters for Zotero-native metadata search.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct SearchItemsParams {
    #[schemars(description = "Search query (Zotero q parameter)")]
    query: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (use 0 for the local API)")]
    library_id: String,
}

/// Parameters for listing collections.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct ListCollectionsParams {
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (use 0 for the local API)")]
    library_id: String,
}

/// Parameters for listing items in a collection.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct GetCollectionItemsParams {
    #[schemars(description = "Collection key")]
    collection_key: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (use 0 for the local API)")]
    library_id: String,
}

/// Parameters for listing tags.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct ListTagsParams {
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (use 0 for the local API)")]
    library_id: String,
}

// --- Write tool parameter structs ---

/// Parameters for partially updating a Zotero item via PATCH.
///
/// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
/// Only the fields supplied in `patch` are modified — unspecified fields are
/// left untouched (PATCH semantics, the primary write path).
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct PatchItemParams {
    #[schemars(description = "Zotero item key (e.g. ABCD2345)")]
    item_key: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (numeric user ID or group ID)")]
    library_id: String,
    #[schemars(
        description = "Expected version (If-Unmodified-Since-Version precondition). Obtain from a prior read's library_version."
    )]
    version: i64,
    #[schemars(description = "Partial update body — only supplied fields are modified.")]
    patch: types::ItemPatch,
}

/// Parameters for creating a new Zotero item via POST.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct CreateItemParams {
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (numeric user ID or group ID)")]
    library_id: String,
    #[schemars(description = "Full item body to create.")]
    item: types::ItemData,
    #[schemars(
        description = "Optional library version precondition (If-Unmodified-Since-Version). If omitted, a write token prevents duplicate creates."
    )]
    library_version: Option<i64>,
}

/// Parameters for deleting a Zotero item via DELETE.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct DeleteItemParams {
    #[schemars(description = "Zotero item key (e.g. ABCD2345)")]
    item_key: String,
    #[schemars(description = "Library type: 'users' or 'groups'")]
    library_type: String,
    #[schemars(description = "Library ID (numeric user ID or group ID)")]
    library_id: String,
    #[schemars(description = "Expected version (If-Unmodified-Since-Version precondition).")]
    version: i64,
}

// --- Write response models ---

/// Success response for write operations.
///
/// Surfaces the affected item key and the new version from the
/// `Last-Modified-Version` response header, satisfying the spec requirement:
/// "reports the resulting updated version information on success."
#[derive(Debug, Clone, serde::Serialize)]
struct WriteResponse {
    /// The item key affected by the write.
    item_key: String,
    /// The new version from the `Last-Modified-Version` response header.
    new_version: i64,
}

impl WriteResponse {
    fn from_result(result: WriteResult) -> Self {
        Self {
            item_key: result.item_key,
            new_version: result.new_version,
        }
    }
}

/// Structured conflict response for version-mismatch (HTTP 412) errors.
///
/// Carries the information a caller needs to retry with a fresh version:
/// the item key, the version they supplied, and the server's current version
/// (if available). Satisfies the spec requirement: "returns a structured
/// conflict response that indicates the update must be retried with fresh
/// version information."
#[derive(Debug, Clone, serde::Serialize)]
struct ConflictResponse {
    /// The item key that had the conflict.
    item_key: String,
    /// The version the caller supplied as the precondition.
    expected_version: i64,
    /// The server's current version, if available in the 412 response headers.
    server_version: Option<i64>,
    /// Human-readable guidance indicating the update must be retried.
    message: String,
}

// --- Server ---

/// MCP server exposing Zotero read and write tools as thin adapters over the
/// shared [`ZoteroReadService`] and [`ZoteroWriteService`].
///
/// The server holds services constructed from environment configuration. Tool
/// handlers delegate to these services and wrap results into structured MCP
/// responses that preserve Zotero version context. Reads use the local API;
/// writes use the web API (ARCHITECTURE.md invariant #3).
///
/// The server is constructed in two stages to separate static tool metadata
/// from runtime configuration:
///
/// 1. [`new`](ZoteroMcpServer::new) builds the server cheaply — tool metadata is
///    compiled by the `#[tool_router]` macro and is available immediately. No
///    environment variables, network, or config are needed. This lets the
///    `list_tools` example inspect the tool surface without spinning up the
///    server.
/// 2. [`configure`](ZoteroMcpServer::configure) injects the [`ZoteroReadService`]
///    from a [`ZoteroConfig`]. Until this is called, read-tool handlers return an
///    "unconfigured" MCP error rather than panicking.
///
/// This split mirrors the idiomatic rmcp pattern (cheap `new()` + deferred
/// runtime wiring) and keeps tool-metadata inspection decoupled from external
/// dependencies.
#[derive(Clone)]
pub struct ZoteroMcpServer {
    /// The read service, injected by [`configure`](ZoteroMcpServer::configure).
    /// `None` until configured — read handlers return an error in that state.
    read_service: Option<ZoteroReadService>,
    write_service: Option<ZoteroWriteService>,
}

impl ZoteroMcpServer {
    /// Creates a new, unconfigured MCP server.
    ///
    /// Tool metadata (names, descriptions, parameter schemas) is compiled
    /// statically by the `#[tool_router]` macro and is available immediately
    /// via [`ZoteroMcpServer::tool_router()`]. Read-tool handlers are NOT
    /// operational until [`configure`](Self::configure) is called.
    ///
    /// This is the right entry point for code that only wants to inspect the
    /// tool surface (e.g. the `list_tools` example) without environment or
    /// network access.
    pub fn new() -> Self {
        Self {
            read_service: None,
            write_service: None,
        }
    }

    /// Configures the server with a [`ZoteroConfig`], building the
    /// [`ZoteroReadService`] that backs the read-tool handlers and the [`ZoteroWriteService`]
    /// backing the write-tool handlers.
    ///
    /// Builds an HTTP client targeting the configured local API base URL — no
    /// network call is made (the client connects lazily on first request). The
    /// local API requires no API key, so this succeeds even without one set.
    ///
    /// Consumes and returns `self` for chaining:
    ///
    /// ```ignore
    /// let server = ZoteroMcpServer::new()
    ///     .configure(&config)
    ///     .expect("read service construction");
    /// ```
    ///
    /// Returns `anyhow::Result` because construction may fail with either a
    /// [`ReadError`] (read service) or a [`WriteError`] (write service); this is
    /// a wiring/setup boundary, so `anyhow` matches the convention over a
    /// dedicated joined enum.
    pub fn configure(mut self, config: &ZoteroConfig) -> anyhow::Result<Self> {
        self.read_service = Some(ZoteroReadService::new(config)?);
        self.write_service = Some(ZoteroWriteService::new(config)?);
        Ok(self)
    }

    /// Returns the configured read service, or an MCP error if
    /// [`configure`](Self::configure) has not been called.
    ///
    /// All read-tool handlers route through this so an unconfigured server
    /// returns a structured error (`internal_error`) rather than panicking.
    fn read_service(&self) -> Result<&ZoteroReadService, McpError> {
        self.read_service
            .as_ref()
            .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))
    }

    /// Returns the configured write service, or an MCP error if
    /// [`configure`](Self::configure) has not been called.
    ///
    /// All write-tool handlers route through this so an unconfigured server
    /// returns a structured error (`internal_error`) rather than panicking.
    fn write_service(&self) -> Result<&ZoteroWriteService, McpError> {
        self.write_service
            .as_ref()
            .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))
    }
}

impl Default for ZoteroMcpServer {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router(vis = "pub", server_handler)]
impl ZoteroMcpServer {
    /// Simple health check for the MCP server.
    #[tool(description = "Health check returning 'pong'.")]
    fn ping(&self) -> String {
        "pong".to_string()
    }

    /// Retrieves a single Zotero item by key from the local API.
    #[tool(
        name = "zotero_get_item",
        description = "Retrieve a Zotero item by library identity and item key from the local Zotero API. Returns the item with version context."
    )]
    async fn zotero_get_item(&self, Parameters(params): Parameters<GetItemParams>) -> Result<CallToolResult, McpError> {
        let resp = self
            .read_service()?
            .get_item(&params.library_type, &params.library_id, &params.item_key)
            .await
            .map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    /// Retrieves child items (notes, attachments) for a parent item.
    #[tool(
        name = "zotero_get_item_children",
        description = "Retrieve child items (notes, attachments) for a parent Zotero item from the local API."
    )]
    async fn zotero_get_item_children(
        &self,
        Parameters(params): Parameters<GetItemChildrenParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .read_service()?
            .get_item_children(&params.library_type, &params.library_id, &params.item_key)
            .await
            .map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    /// Performs a Zotero-native metadata search (NOT semantic search).
    #[tool(
        name = "zotero_search_items",
        description = "Search Zotero items by metadata/full-text query (Zotero q parameter). This is native Zotero search, not semantic retrieval."
    )]
    async fn zotero_search_items(
        &self,
        Parameters(params): Parameters<SearchItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .read_service()?
            .search_items(&params.library_type, &params.library_id, &params.query)
            .await
            .map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    /// Lists all collections in the library.
    #[tool(
        name = "zotero_list_collections",
        description = "List all Zotero collections in the library from the local API."
    )]
    async fn zotero_list_collections(
        &self,
        Parameters(params): Parameters<ListCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .read_service()?
            .list_collections(&params.library_type, &params.library_id)
            .await
            .map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    /// Lists items in a collection.
    #[tool(name = "zotero_get_collection_items", description = "List items in a Zotero collection from the local API.")]
    async fn zotero_get_collection_items(
        &self,
        Parameters(params): Parameters<GetCollectionItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self
            .read_service()?
            .get_collection_items(&params.library_type, &params.library_id, &params.collection_key)
            .await
            .map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    /// Lists all tags in the library.
    #[tool(name = "zotero_list_tags", description = "List all Zotero tags in the library from the local API.")]
    async fn zotero_list_tags(
        &self,
        Parameters(params): Parameters<ListTagsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp =
            self.read_service()?.list_tags(&params.library_type, &params.library_id).await.map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }

    // --- Write tool handlers (thin adapters over ZoteroWriteService) ---
    //
    // These handlers route metadata edits through the Zotero WEB API via
    // `ZoteroWriteService` (ARCHITECTURE.md invariant #3). Each handler
    // forwards the `If-Unmodified-Since-Version` precondition and returns the
    // updated version from `Last-Modified-Version` on success. On 412, a
    // structured conflict response is returned.

    /// Partially updates a Zotero item via PATCH (web API).
    ///
    /// Only the fields supplied in `patch` are modified. The `version`
    /// parameter is forwarded as `If-Unmodified-Since-Version`; a version
    /// mismatch returns a structured conflict response.
    #[tool(
        name = "zotero_patch_item",
        description = "Partially update a Zotero item's metadata via the web API (PATCH). Only supplied fields are modified. Requires a version precondition for optimistic concurrency."
    )]
    async fn zotero_patch_item(
        &self,
        Parameters(params): Parameters<PatchItemParams>,
    ) -> Result<CallToolResult, McpError> {
        let library_id = parse_library_id(&params.library_id)?;
        let result = self
            .write_service()?
            .patch_item(&params.library_type, library_id, &params.item_key, params.version, params.patch)
            .await
            .map_err(map_write_error)?;
        Ok(write_success(result))
    }

    /// Creates a new Zotero item via POST (web API).
    ///
    /// Returns the created item key and the new version. If `library_version`
    /// is omitted, a write token prevents duplicate creates from retries.
    #[tool(
        name = "zotero_create_item",
        description = "Create a new Zotero item via the web API (POST). Returns the created item key and version."
    )]
    async fn zotero_create_item(
        &self,
        Parameters(params): Parameters<CreateItemParams>,
    ) -> Result<CallToolResult, McpError> {
        let library_id = parse_library_id(&params.library_id)?;
        let result = self
            .write_service()?
            .create_item(&params.library_type, library_id, params.item, params.library_version)
            .await
            .map_err(map_write_error)?;
        Ok(write_success(result))
    }

    /// Deletes a Zotero item via DELETE (web API).
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`;
    /// a version mismatch returns a structured conflict response.
    #[tool(
        name = "zotero_delete_item",
        description = "Delete a Zotero item via the web API (DELETE). Requires a version precondition for optimistic concurrency."
    )]
    async fn zotero_delete_item(
        &self,
        Parameters(params): Parameters<DeleteItemParams>,
    ) -> Result<CallToolResult, McpError> {
        let library_id = parse_library_id(&params.library_id)?;
        let result = self
            .write_service()?
            .delete_item(&params.library_type, library_id, &params.item_key, params.version)
            .await
            .map_err(map_write_error)?;
        Ok(write_success(result))
    }
}

// --- Helpers ---

/// Wraps a [`VersionedResponse`] into a successful [`CallToolResult`] with the
/// payload as a JSON content block, preserving the `library_version` field.
fn versioned_success<T: serde::Serialize>(resp: crate::zotero_read_service::VersionedResponse<T>) -> CallToolResult {
    let envelope = VersionedEnvelope {
        data: resp.data,
        library_version: resp.library_version,
    };
    match ContentBlock::json(envelope) {
        Ok(content) => CallToolResult::success(vec![content]),
        Err(e) => {
            // Serialization should not fail for our own envelope, but handle
            // defensively rather than panicking.
            CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize response: {e}"))])
        }
    }
}

/// Maps a [`ReadError`] to an MCP error response.
///
/// Uses `anyhow`-style context at the binary boundary per `ARCHITECTURE.md`:
/// the MCP handler returns a structured error to the MCP client rather than
/// propagating a typed error.
fn map_read_error(e: ReadError) -> McpError {
    let message = format!("{e}");
    match e.inner() {
        ZoteroApiError::Config(_) => McpError::invalid_params(message, None),
        ZoteroApiError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

// --- Write helpers ---

/// Wraps a [`WriteResult`] into a successful [`CallToolResult`] with the
/// payload as a JSON content block, surfacing the updated version.
fn write_success(result: WriteResult) -> CallToolResult {
    let response = WriteResponse::from_result(result);
    match ContentBlock::json(response) {
        Ok(content) => CallToolResult::success(vec![content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize write response: {e}"))]),
    }
}

/// Maps a [`WriteError`] to an MCP error response.
///
/// - `WriteError::Conflict` → structured conflict data in the error's `data`
///   field, carrying `item_key`, `expected_version`, `server_version`, and a
///   retry guidance message. Uses `McpError::internal_error` because the
///   request was well-formed but the optimistic-concurrency precondition
///   failed — the structured `data` carries the conflict details.
/// - `WriteError::Config` → `McpError::invalid_params` (caller misconfigured).
/// - `WriteError::Api` with 404 → `McpError::resource_not_found`.
/// - Other errors → `McpError::internal_error`.
fn map_write_error(e: WriteError) -> McpError {
    let message = format!("{e}");
    match &e {
        WriteError::Conflict {
            item_key,
            expected_version,
            server_version,
        } => {
            let conflict = ConflictResponse {
                item_key: item_key.clone(),
                expected_version: *expected_version,
                server_version: *server_version,
                message: format!(
                    "Version conflict: item {item_key} changed since version {expected_version}. \
                     Retry with fresh version information."
                ),
            };
            let data = serde_json::to_value(&conflict).ok();
            McpError::internal_error(message, data)
        }
        WriteError::Config(_) => McpError::invalid_params(message, None),
        WriteError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

/// Parses the string `library_id` parameter into the `i64` the write service
/// expects. Returns an `invalid_params` MCP error if the value is not numeric.
fn parse_library_id(library_id: &str) -> Result<i64, McpError> {
    library_id
        .parse::<i64>()
        .map_err(|_| McpError::invalid_params(format!("library_id must be a numeric value, got '{library_id}'"), None))
}

/// Loads Zotero configuration from environment variables.
///
/// Variables:
/// - `ZOTERO_API_KEY` — API key (for web API; not needed for local reads)
/// - `ZOTERO_LIBRARY_ID` — library ID (default: 0 for the local API)
/// - `ZOTERO_LIBRARY_TYPE` — library type (default: users)
/// - `ZOTERO_LOCAL_BASE_URL` — local API base URL (default: http://localhost:23119/api/)
/// - `ZOTERO_WEB_BASE_URL` — web API base URL (default: https://api.zotero.org)
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` and `config_from_env` are used) and the lib crate (where
/// `ZoteroMcpServer::new` / `tools` are the public entry points). Each crate
/// uses a disjoint subset, so one always sees the other's entrypoint as dead.
#[allow(dead_code)]
fn config_from_env() -> anyhow::Result<ZoteroConfig> {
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

    Ok(ZoteroConfig {
        local_base_url,
        web_base_url,
        api_key,
        library_id,
        library_type,
    })
}

/// Start the MCP server on stdio and block until the transport closes.
///
/// Constructs the [`ZoteroMcpServer`] from environment configuration. Returns
/// an error if the read or write service cannot be constructed (e.g. invalid
/// base URL, or missing API key for the write service).
///
/// `#[allow(dead_code)]`: see [`config_from_env`] — this module is compiled by
/// both the binary crate (where `serve` is the entrypoint) and the lib crate
/// (where `ZoteroMcpServer::new` / `configure` are the public entry points).
/// Each crate uses a disjoint subset, so one always sees the other's entrypoint
/// as dead.
#[allow(dead_code)]
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = config_from_env()?;
    let service = ZoteroMcpServer::new().configure(&config)?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
