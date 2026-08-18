//! MCP server construction and stdio transport startup.
//!
//! This module owns bringing the MCP server up: reading environment
//! configuration, constructing the [`ZoteroMcpServer`] (from [`super::tools`]),
//! and running the rmcp stdio transport until it closes. It is the intended
//! extension point for the future HTTP MCP transport — transport selection
//! belongs here, not in the tool router.

use crate::integrations::ZoteroConfig;

use super::tools::ZoteroMcpServer;

/// Start the MCP server on stdio and block until the transport closes.
///
/// Constructs the [`ZoteroMcpServer`] from environment configuration. Returns
/// an error if the driver cannot be constructed.
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` is the entrypoint via `delivery::cli`) and the lib crate
/// (where `ZoteroMcpServer::new` / `configure` are the public entry points).
#[allow(dead_code)]
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = ZoteroConfig::from_env();
    let service = ZoteroMcpServer::new().configure(&config).await?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
