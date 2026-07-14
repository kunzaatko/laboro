//! MCP tool surface and request/response models.
//!
//! This module owns the public MCP boundary. It adapts shared services to the
//! tool surface and must not contain Zotero, Qdrant, or MinerU internals.

use rmcp::{tool, tool_router};

/// A minimal MCP server handler exposing a health-check tool.
#[derive(Debug, Clone)]
pub(crate) struct ZoteroMcpServer;

#[tool_router(server_handler)]
impl ZoteroMcpServer {
    /// Simple health check for the MCP server.
    #[tool(description = "Health check returning 'pong'.")]
    fn ping(&self) -> String {
        "pong".to_string()
    }
}

/// Start the MCP server on stdio and block until the transport closes.
pub(crate) async fn serve() -> anyhow::Result<()> {
    let service = ZoteroMcpServer;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
