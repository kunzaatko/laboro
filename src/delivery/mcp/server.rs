//! MCP server construction and stdio transport startup.
//!
//! This module owns bringing the MCP server up: loading the centralized typed
//! configuration (the only allowed configuration source), constructing the
//! [`ZoteroMcpServer`] (from [`super::tools`]), and running the rmcp stdio
//! transport until it closes. It is the intended extension point for the
//! future HTTP MCP transport — transport selection belongs here, not in the
//! tool router.

use crate::config::ResolvedConfig;
use secrecy::ExposeSecret;

use super::tools::ZoteroMcpServer;

/// Start the MCP server on stdio and block until the transport closes.
///
/// Composes the Zotero capability value from the resolved application
/// configuration and resolves the secret reference for the web API key
/// command-scoped (MCP always needs it when a key is configured). Returns an
/// error if the driver cannot be constructed.
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` is the entrypoint via `delivery::cli`) and the lib crate
/// (where `ZoteroMcpServer::new` / `configure` are the public entry points).
#[allow(dead_code)]
pub(crate) async fn serve(resolved: ResolvedConfig) -> anyhow::Result<()> {
    let api_key = resolved
        .zotero_api_secret()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .map(|secret| secret.expose_secret().to_owned());
    let config = resolved.zotero_capability_value(api_key);
    let service = ZoteroMcpServer::new().configure(&config).await?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}
