//! MCP tool surface and request/response models.
//!
//! This module owns the public MCP boundary. It adapts shared services to the
//! tool surface and must not contain Zotero, Qdrant, or MinerU internals.
//!
//! ## Thin Adapter Rule (ARCHITECTURE.md invariant #1)
//!
//! Every tool handler in this module is a thin adapter: it parses typed
//! parameters, delegates to [`ZoteroReadService`], and wraps the result into a
//! structured MCP response. No business logic lives here — the `index`
//! subcommand reuses the same read service without going through MCP.
//!
//! ## Version Context (spec requirement)
//!
//! Read responses preserve the Zotero `Last-Modified-Version` header by
//! including the `library_version` field in each structured response. This
//! allows callers to forward the version as `If-Unmodified-Since-Version` on
//! subsequent writes.
//!
//! ## Native vs Semantic Search (invariant #8)
//!
//! [`zotero_search_items`] performs Zotero-native metadata search only. It
//! does not consult the semantic vector backend — that is a separate
//! capability.

use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, model::*, schemars, tool, tool_router};

use crate::integrations::ZoteroConfig;
use crate::zotero_read_service::{ReadError, ZoteroReadService};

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
    #[serde(flatten)]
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

// --- Server ---

/// MCP server exposing Zotero read tools as thin adapters over the shared
/// [`ZoteroReadService`].
///
/// The server holds a [`ZoteroReadService`] constructed from environment
/// configuration. Tool handlers delegate to this service and wrap results into
/// structured MCP responses that preserve Zotero version context.
#[derive(Clone)]
pub(crate) struct ZoteroMcpServer {
    read_service: ZoteroReadService,
}

#[tool_router(server_handler)]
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
            .read_service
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
            .read_service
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
            .read_service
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
            .read_service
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
            .read_service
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
            self.read_service.list_tags(&params.library_type, &params.library_id).await.map_err(map_read_error)?;
        Ok(versioned_success(resp))
    }
}

// --- Helpers ---

/// Wraps a [`VersionedResponse`] into a successful [`CallToolResult`] with the
/// payload as a JSON content block, preserving the `library_version` field.
fn versioned_success<T: serde::Serialize>(
    resp: crate::integrations::zotero_local::VersionedResponse<T>,
) -> CallToolResult {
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
    match &e {
        ReadError::Config(_) => McpError::invalid_params(message, None),
        ReadError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

/// Loads Zotero configuration from environment variables.
///
/// Variables:
/// - `ZOTERO_LOCAL` — whether to use the local API (default: true)
/// - `ZOTERO_API_KEY` — API key (for web API; not needed for local reads)
/// - `ZOTERO_LIBRARY_ID` — library ID (default: 0 for the local API)
/// - `ZOTERO_LIBRARY_TYPE` — library type (default: users)
/// - `ZOTERO_LOCAL_BASE_URL` — local API base URL (default: http://localhost:23119/api/)
/// - `ZOTERO_WEB_BASE_URL` — web API base URL (default: https://api.zotero.org)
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
/// an error if the read service cannot be constructed (e.g. invalid local API
/// base URL).
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = config_from_env()?;
    let read_service = ZoteroReadService::new(&config)?;
    let service = ZoteroMcpServer {
        read_service,
    };
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
