mod config;
mod delivery;
mod integrations;
mod semantic;
mod zotero;

#[cfg(test)]
mod routing_boundary_tests;

#[cfg(test)]
#[allow(dead_code, reason = "unit tests exercise selected pure build generators")]
#[path = "../build_support/mod.rs"]
mod build_support;
#[cfg(test)]
mod schema_codegen_tests;

use clap::Parser;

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
    use tracing_subscriber::{EnvFilter, fmt::writer::MakeWriterExt};

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("error"));
    // Route to stderr; the `with_max_level`/writer chaining keeps it simple.
    let writer = std::io::stderr.with_max_level(tracing::Level::TRACE);
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(writer).try_init();
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    init_tracing();
    let cli = delivery::cli::Cli::parse();

    let result = match cli.command {
        delivery::cli::Command::Mcp {
            config,
        } => delivery::cli::run_mcp(config).await,
        delivery::cli::Command::Index(index) => match index {
            delivery::cli::IndexCommand::Extract(selectors) => delivery::cli::run_index_extract(selectors).await,
            delivery::cli::IndexCommand::Add {
                selectors,
                into,
            } => delivery::cli::run_index_add(selectors, into).await,
            delivery::cli::IndexCommand::Sync {
                selectors,
                into,
            } => delivery::cli::run_index_sync(selectors, into).await,
        },
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
