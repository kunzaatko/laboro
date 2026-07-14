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
//! ## Active Library Context (v1 contract)
//!
//! The active Zotero library identity (`library_type`, `library_id`) is sourced
//! from [`ZoteroConfig`] at server configuration time. Core tool inputs do NOT
//! accept per-call `library_id` or `library_type` — every tool result includes
//! the active library identity in its `context` field so the caller always
//! knows which library was targeted.
//!
//! ## Version Context (spec requirement)
//!
//! Read and write responses preserve the Zotero `Last-Modified-Version` header
//! by including the `library_version` field in the structured `context`. This
//! allows callers to forward the version as `If-Unmodified-Since-Version` on
//! subsequent writes.
//!
//! ## Native vs Semantic Search (invariant #8)
//!
//! [`ZoteroMcpServer::zotero_search_items`] performs Zotero-native metadata
//! search only. It does not consult the semantic vector backend — that is a
//! separate capability.

use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, model::*, schemars, tool, tool_router};

use crate::integrations::ZoteroApiError;
use crate::integrations::ZoteroConfig;
use crate::zotero_read_service::{ReadError, ZoteroReadService};
use crate::zotero_write_service::{WriteError, ZoteroWriteService};

// --- v1 structured output envelope types ---

/// Execution context included in every tool result.
///
/// Carries the active library identity, the backend source used, and the
/// most relevant Zotero version context. Satisfies the spec requirement:
/// "context SHALL include at least library.type, library.id, source, and
/// library_version when available."
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ToolContext {
    /// The active Zotero library identity.
    pub library: LibraryIdentity,
    /// The backend source: `"local-api"` (reads) or `"web-api"` (writes).
    pub source: String,
    /// The Zotero library version from `Last-Modified-Version`, when available.
    /// Forward this as `If-Unmodified-Since-Version` on subsequent writes.
    pub library_version: Option<i64>,
}

/// Active Zotero library identity.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct LibraryIdentity {
    /// Library type: `"users"` or `"groups"`.
    #[serde(rename = "type")]
    pub library_type: String,
    /// Library ID (numeric user ID or group ID).
    pub id: String,
}

/// Common envelope for read tool results.
///
/// Every read tool returns this envelope with stable top-level fields:
/// `summary`, `context`, domain `data`, optional `page`, `warnings`, and
/// `partial_failures`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ReadResult<T> {
    /// Short text summary suitable for MCP `content`.
    pub summary: String,
    /// Execution context (library, source, version).
    pub context: ToolContext,
    /// Domain-specific result data (items, collections, tags, attachment).
    pub data: T,
    /// Pagination metadata, when the result is paginated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
    /// Non-fatal warnings encountered during the operation.
    pub warnings: Vec<String>,
    /// Partial failures for items that could not be fully resolved.
    pub partial_failures: Vec<PartialFailure>,
}

/// Common envelope for write tool results.
///
/// Every write tool returns this envelope with per-operation outcomes.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct WriteResultEnvelope {
    /// Short text summary suitable for MCP `content`.
    pub summary: String,
    /// Execution context (library, source, version).
    pub context: ToolContext,
    /// Per-operation outcomes.
    pub results: Vec<OperationResult>,
    /// Non-fatal warnings.
    pub warnings: Vec<String>,
    /// Partial failures for operations that did not succeed.
    pub partial_failures: Vec<PartialFailure>,
}

/// Pagination metadata for paginated read results.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct PageInfo {
    /// Number of items returned in this page.
    pub returned: usize,
    /// Opaque cursor for the next page, if more results remain.
    pub next_cursor: Option<String>,
}

/// A partial failure for a single item or operation.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct PartialFailure {
    /// The target identifier (item key, collection key, etc.).
    pub target: String,
    /// Human-readable error message.
    pub message: String,
    /// Whether the caller may retry this operation.
    pub retryable: bool,
}

/// Per-operation outcome for write tools.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct OperationResult {
    /// The operation discriminator (e.g. `"create_item"`, `"patch_item"`).
    pub op: String,
    /// Status: `"success"`, `"conflict"`, or `"error"`.
    pub status: String,
    /// The primary target key for this operation, when one exists.
    pub target_key: Option<String>,
    /// The new version from `Last-Modified-Version`, on success.
    pub new_version: Option<i64>,
    /// Conflict details, when `status` is `"conflict"`.
    pub conflict: Option<ConflictDetail>,
}

/// Structured conflict detail for version-mismatch (HTTP 412) outcomes.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct ConflictDetail {
    /// The version the caller supplied as the precondition.
    pub expected_version: i64,
    /// The server's current version, if available.
    pub server_version: Option<i64>,
    /// Human-readable retry guidance.
    pub message: String,
    /// Whether the caller may retry with fresh version information.
    pub retryable: bool,
}

// --- v1 tool parameter structs ---
//
// Per the v1 contract, NO tool parameter includes `library_id` or
// `library_type` — the active library is sourced from configuration.

/// Parameters for `zotero_search_items`.
///
/// v1 input shape: `query`, `filters`, `sort`, `page`, `include`.
/// Group 2 will flesh out the full filter/sort/include sections; for now the
/// minimal `query` field is present so the tool is callable.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct SearchItemsParams {
    #[schemars(description = "Search query text (Zotero q parameter)")]
    query: String,
}

/// Parameters for `zotero_get_items`.
///
/// v1 input shape: `item_keys`, `include`.
/// Group 2 will add the `include` expansion section.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct GetItemsParams {
    #[schemars(description = "One or more Zotero item keys (e.g. ABCD2345)")]
    item_keys: Vec<String>,
}

/// Parameters for `zotero_list_collections`.
///
/// v1 input shape: `scope`, `page`, `include`.
/// Group 2 will flesh out scope/page/include.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct ListCollectionsParams {}

/// Parameters for `zotero_list_tags`.
///
/// v1 input shape: `filters`, `page`, `include`.
/// Group 2 will flesh out filters/page/include.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct ListTagsParams {}

/// Parameters for `zotero_get_attachment_content`.
///
/// v1 input shape: `target`, `content`, optional `page`.
/// Group 2 will implement the full discriminated target/content model.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct GetAttachmentContentParams {
    #[schemars(description = "Attachment key or parent item key to resolve")]
    target_key: String,
}

/// Parameters for `zotero_write_items`.
///
/// v1 input shape: `operations[]`, `options`.
/// Group 3 will implement the full discriminated batch operation model.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct WriteItemsParams {}

/// Parameters for `zotero_write_collections`.
///
/// v1 input shape: `operations[]`, `options`.
/// Group 3 will implement the full discriminated batch operation model.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct WriteCollectionsParams {}

/// Parameters for `zotero_write_attachments`.
///
/// v1 input shape: `operations[]`, `options`.
/// Group 3 will implement the full discriminated batch operation model.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
struct WriteAttachmentsParams {}

// --- Server ---

/// MCP server exposing Zotero read and write tools as thin adapters over the
/// shared [`ZoteroReadService`] and [`ZoteroWriteService`].
///
/// The server holds services constructed from environment configuration. Tool
/// handlers delegate to these services and wrap results into structured MCP
/// responses that preserve Zotero version context. Reads use the local API;
/// writes use the web API (ARCHITECTURE.md invariant #3).
///
/// ## Active Library Context
///
/// The active Zotero library identity is sourced from [`ZoteroConfig`] at
/// [`configure`](Self::configure) time. Core tool inputs do NOT accept
/// per-call `library_id` or `library_type`. Every tool result includes the
/// active library identity in its `context` field.
///
/// ## Two-Stage Construction
///
/// 1. [`new`](ZoteroMcpServer::new) builds the server cheaply — tool metadata is
///    compiled by the `#[tool_router]` macro and is available immediately. No
///    environment variables, network, or config are needed.
/// 2. [`configure`](ZoteroMcpServer::configure) injects the services from a
///    [`ZoteroConfig`]. Until this is called, tool handlers return an
///    "unconfigured" MCP error rather than panicking.
#[derive(Clone)]
pub struct ZoteroMcpServer {
    /// The read service, injected by [`configure`](ZoteroMcpServer::configure).
    /// `None` until configured — read handlers return an error in that state.
    read_service: Option<ZoteroReadService>,
    write_service: Option<ZoteroWriteService>,
    /// The active library identity, sourced from config at configure time.
    /// Included in every tool result's `context`.
    library: Option<LibraryIdentity>,
}

impl ZoteroMcpServer {
    /// Creates a new, unconfigured MCP server.
    ///
    /// Tool metadata (names, descriptions, parameter schemas) is compiled
    /// statically by the `#[tool_router]` macro and is available immediately
    /// via [`ZoteroMcpServer::tool_router()`]. Tool handlers are NOT
    /// operational until [`configure`](Self::configure) is called.
    pub fn new() -> Self {
        Self {
            read_service: None,
            write_service: None,
            library: None,
        }
    }

    /// Configures the server with a [`ZoteroConfig`], building the
    /// [`ZoteroReadService`] and [`ZoteroWriteService`] and capturing the
    /// active library identity for inclusion in every tool result.
    ///
    /// Builds HTTP clients targeting the configured local and web API base
    /// URLs — no network call is made (clients connect lazily on first
    /// request). The local API requires no API key, so read service
    /// construction succeeds even without one set.
    ///
    /// Returns `anyhow::Result` because construction may fail with either a
    /// [`ReadError`] (read service) or a [`WriteError`] (write service); this
    /// is a wiring/setup boundary, so `anyhow` matches the convention.
    pub fn configure(mut self, config: &ZoteroConfig) -> anyhow::Result<Self> {
        self.read_service = Some(ZoteroReadService::new(config)?);
        // The write service requires an API key; if it's missing, we log a
        // warning but still configure reads. Write tools will return an error
        // when called.
        match ZoteroWriteService::new(config) {
            Ok(ws) => self.write_service = Some(ws),
            Err(e) => {
                // Write service construction failed (likely missing API key).
                // We still configure reads so read tools work. Write handlers
                // will return an "unconfigured" error.
                eprintln!("Warning: write service not configured: {e}");
            }
        }
        self.library = Some(LibraryIdentity {
            library_type: config.library_type.clone(),
            id: config.library_id.clone(),
        });
        Ok(self)
    }

    /// Returns the configured read service, or an MCP error if
    /// [`configure`](Self::configure) has not been called.
    fn read_service(&self) -> Result<&ZoteroReadService, McpError> {
        self.read_service
            .as_ref()
            .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))
    }

    /// Returns the configured write service, or an MCP error if
    /// [`configure`](Self::configure) has not been called or the write service
    /// could not be constructed (e.g. missing API key).
    #[allow(dead_code)]
    fn write_service(&self) -> Result<&ZoteroWriteService, McpError> {
        self.write_service.as_ref().ok_or_else(|| {
            McpError::internal_error("write service is not configured (API key required for writes)", None)
        })
    }

    /// Returns the active library identity for tool result context, or an
    /// MCP error if the server is not configured.
    fn library_context(&self, source: &str, library_version: Option<i64>) -> Result<ToolContext, McpError> {
        Ok(ToolContext {
            library: self
                .library
                .clone()
                .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))?,
            source: source.to_owned(),
            library_version,
        })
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

    // --- V1 Read tools ---

    /// Searches Zotero items by query with filters, sort, and pagination.
    ///
    /// This is native Zotero metadata search, NOT semantic retrieval.
    /// Uses the active configured library.
    #[tool(description = "Search Zotero items by query with filters, sort, and pagination.")]
    async fn zotero_search_items(
        &self,
        Parameters(params): Parameters<SearchItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self.read_service()?.search_items(&params.query).await.map_err(map_read_error)?;
        let context = self.library_context("local-api", resp.library_version)?;
        let result = ReadResult {
            summary: format!("Found {} item(s) matching '{}'", resp.data.len(), params.query),
            context,
            data: resp.data,
            page: None,
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Gets one or more Zotero items by key with optional expansions.
    ///
    /// Uses the active configured library.
    #[tool(description = "Get one or more Zotero items by key with optional expansions.")]
    async fn zotero_get_items(
        &self,
        Parameters(params): Parameters<GetItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut items = Vec::with_capacity(params.item_keys.len());
        let mut failures = Vec::new();
        let mut library_version: Option<i64> = None;

        for key in &params.item_keys {
            match self.read_service()?.get_item(key).await {
                Ok(resp) => {
                    items.push(resp.data);
                    if library_version.is_none() {
                        library_version = resp.library_version;
                    }
                }
                Err(e) => {
                    let retryable = !matches!(
                        e.inner(),
                        ZoteroApiError::Api {
                            status: 404,
                            ..
                        }
                    );
                    failures.push(PartialFailure {
                        target: key.clone(),
                        message: format!("{e}"),
                        retryable,
                    });
                }
            }
        }

        let context = self.library_context("local-api", library_version)?;
        let result = ReadResult {
            summary: format!("Retrieved {} of {} requested item(s)", items.len(), params.item_keys.len()),
            context,
            data: items,
            page: None,
            warnings: Vec::new(),
            partial_failures: failures,
        };
        Ok(read_result_success(result))
    }

    /// Lists Zotero collections with scope and pagination.
    ///
    /// Uses the active configured library.
    #[tool(description = "List Zotero collections with scope and pagination.")]
    async fn zotero_list_collections(
        &self,
        Parameters(_params): Parameters<ListCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self.read_service()?.list_collections().await.map_err(map_read_error)?;
        let context = self.library_context("local-api", resp.library_version)?;
        let result = ReadResult {
            summary: format!("Found {} collection(s)", resp.data.len()),
            context,
            data: resp.data,
            page: None,
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Lists Zotero tags with filters and pagination.
    ///
    /// Uses the active configured library.
    #[tool(description = "List Zotero tags with filters and pagination.")]
    async fn zotero_list_tags(
        &self,
        Parameters(_params): Parameters<ListTagsParams>,
    ) -> Result<CallToolResult, McpError> {
        let resp = self.read_service()?.list_tags().await.map_err(map_read_error)?;
        let context = self.library_context("local-api", resp.library_version)?;
        let result = ReadResult {
            summary: format!("Found {} tag(s)", resp.data.len()),
            context,
            data: resp.data,
            page: None,
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Gets attachment content (metadata, fulltext, file reference, or page text).
    ///
    /// Uses the active configured library.
    /// Stub: full implementation in group 2.
    #[tool(description = "Get attachment content (metadata, fulltext, file reference, or page text).")]
    async fn zotero_get_attachment_content(
        &self,
        Parameters(_params): Parameters<GetAttachmentContentParams>,
    ) -> Result<CallToolResult, McpError> {
        Err(McpError::internal_error(
            "zotero_get_attachment_content: not yet implemented — will be implemented in group 2",
            None,
        ))
    }

    // --- V1 Write tools ---

    /// Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.
    ///
    /// Uses the active configured library. Routes through the web API.
    /// Stub: full implementation in group 3.
    #[tool(description = "Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.")]
    async fn zotero_write_items(
        &self,
        Parameters(_params): Parameters<WriteItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        Err(McpError::internal_error("zotero_write_items: not yet implemented — will be implemented in group 3", None))
    }

    /// Batch collection mutations: create, rename, reparent, trash.
    ///
    /// Uses the active configured library. Routes through the web API.
    /// Stub: full implementation in group 3.
    #[tool(description = "Batch collection mutations: create, rename, reparent, trash.")]
    async fn zotero_write_collections(
        &self,
        Parameters(_params): Parameters<WriteCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        Err(McpError::internal_error(
            "zotero_write_collections: not yet implemented — will be implemented in group 3",
            None,
        ))
    }

    /// Batch attachment operations: attach file, replace file, trash.
    ///
    /// Uses the active configured library. Routes through the web API.
    /// Stub: full implementation in group 3.
    #[tool(description = "Batch attachment operations: attach file, replace file, trash.")]
    async fn zotero_write_attachments(
        &self,
        Parameters(_params): Parameters<WriteAttachmentsParams>,
    ) -> Result<CallToolResult, McpError> {
        Err(McpError::internal_error(
            "zotero_write_attachments: not yet implemented — will be implemented in group 3",
            None,
        ))
    }
}

// --- Helpers ---

/// Wraps a [`ReadResult`] into a successful [`CallToolResult`] with the
/// payload as a JSON content block (structured content) plus a text mirror.
fn read_result_success<T: serde::Serialize>(result: ReadResult<T>) -> CallToolResult {
    let summary = result.summary.clone();
    match ContentBlock::json(result) {
        Ok(content) => CallToolResult::success(vec![ContentBlock::text(summary), content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize response: {e}"))]),
    }
}

/// Wraps a [`WriteResultEnvelope`] into a successful [`CallToolResult`] with
/// the payload as a JSON content block plus a text mirror.
#[allow(dead_code)]
fn write_result_success(envelope: WriteResultEnvelope) -> CallToolResult {
    let summary = envelope.summary.clone();
    match ContentBlock::json(envelope) {
        Ok(content) => CallToolResult::success(vec![ContentBlock::text(summary), content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize write response: {e}"))]),
    }
}

/// Maps a [`ReadError`] to an MCP error response.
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

/// Maps a [`WriteError`] to an MCP error response.
///
/// - `WriteError::Conflict` → structured conflict data in the error's `data`
///   field.
/// - `WriteError::Config` → `McpError::invalid_params`.
/// - `WriteError::Api` with 404 → `McpError::resource_not_found`.
/// - Other errors → `McpError::internal_error`.
#[allow(dead_code)]
fn map_write_error(e: WriteError) -> McpError {
    let message = format!("{e}");
    match &e {
        WriteError::Conflict {
            item_key,
            expected_version,
            server_version,
        } => {
            let conflict = ConflictDetail {
                expected_version: *expected_version,
                server_version: *server_version,
                message: format!(
                    "Version conflict: item {item_key} changed since version {expected_version}. \
                     Retry with fresh version information."
                ),
                retryable: true,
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

/// Start the MCP server on stdio and block until the transport closes.
///
/// Constructs the [`ZoteroMcpServer`] from environment configuration. Returns
/// an error if the read service cannot be constructed.
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` is the entrypoint) and the lib crate (where
/// `ZoteroMcpServer::new` / `configure` are the public entry points).
#[allow(dead_code)]
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = ZoteroConfig::from_env();
    let service = ZoteroMcpServer::new().configure(&config)?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
