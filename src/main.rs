/// Installs the global `tracing` subscriber for the binary boundary.
///
/// All `tracing::*` macros are no-ops until a subscriber is installed, so
/// without this the driver's verification/configuration logs (the ones that
/// explain a "no usable Zotero read backend" failure) would be invisible.
///
/// Logs are written to **stderr**: the MCP server speaks JSON-RPC over stdout
/// (the rmcp stdio transport), so writing logs to stdout would corrupt the
/// protocol stream. Level filtering is driven by the `RUST_LOG` env var
/// (e.g. `RUST_LOG=zotero_mcp=debug cargo run -- mcp`); absent that, the
/// default is `error` so normal operation stays quiet.
///
/// Uses `try_init` so a subscriber already installed (e.g. by a test harness)
/// is not clobbered.
fn init_tracing() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("error"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).try_init();
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    init_tracing();
    zotero_mcp::run().await
}
