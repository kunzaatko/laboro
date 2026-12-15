//! Test-support binary for ZoteroMCP integration tests.
//!
//! This binary provides subcommands for managing integration test fixtures:
//!
//! - `read-tests-bootstrap`: creates or refreshes the seeded read collection
//!   and items via the Zotero web API. Logs each action and prints a reminder
//!   to sync Zotero before running the read integration suite.
//! - `read-tests-cleanup`: removes the seeded read collection and associated
//!   items via the web API. Logs each cleanup action.
//!
//! ## Routing Boundary (ARCHITECTURE.md invariant #3)
//!
//! All fixture management operations (create/delete collections and items) go
//! through the Zotero **web API** — never the local API. The local API is
//! read-only. The read integration tests themselves use the local API to
//! validate reads against the seeded fixtures after the user syncs.

use anyhow::Result;
use clap::{Parser, Subcommand};

use zotero_mcp_tests::harness;

/// Test-support binary for ZoteroMCP integration test fixture management.
#[derive(Parser)]
#[command(name = "zotero-mcp-test-helper", about = "Manage ZoteroMCP integration test fixtures (bootstrap, cleanup)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// Available fixture management subcommands.
#[derive(Subcommand)]
enum Command {
    /// Create or refresh the seeded read test collection and items.
    ReadTestsBootstrap,
    /// Remove the seeded read test collection and associated items.
    ReadTestsCleanup,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::ReadTestsBootstrap => run_bootstrap().await,
        Command::ReadTestsCleanup => run_cleanup().await,
    }
}

/// Runs the read-tests-bootstrap subcommand.
///
/// Loads Zotero config from environment variables, creates a fixture client,
/// bootstraps the seeded read collection and items, logs each action, and
/// prints a reminder to sync Zotero before running the read integration suite.
async fn run_bootstrap() -> Result<()> {
    println!("=== ZoteroMCP Read Test Bootstrap ===");
    println!();

    let config = zotero_mcp::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    let client = harness::FixtureClient::new(&config)?;

    println!("Creating or refreshing seeded read test collection...");
    println!();

    let summary = harness::bootstrap_read_fixtures(&client).await?;

    for action in &summary.actions {
        println!("  [bootstrap] {action}");
    }

    println!();
    println!("Bootstrap complete.");
    println!("  Collection key: {}", summary.collection_key);
    println!("  Items created:   {}", summary.item_keys.len());
    println!();
    println!("┌──────────────────────────────────────────────────────────────────┐");
    println!("│  Reminder: You must sync Zotero before running the read          │");
    println!("│  integration suite. The local API will not see the fixtures      │");
    println!("│  until Zotero syncs them from the web API.                       │");
    println!("└──────────────────────────────────────────────────────────────────┘");

    Ok(())
}

/// Runs the read-tests-cleanup subcommand.
///
/// Loads Zotero config from environment variables, creates a fixture client,
/// removes the seeded read collection and items, and logs each cleanup action.
async fn run_cleanup() -> Result<()> {
    println!("=== ZoteroMCP Read Test Cleanup ===");
    println!();

    let config = zotero_mcp::test_support::zotero_config_from_default_env().expect("valid ZOTERO_* base URLs");
    let client = harness::FixtureClient::new(&config)?;

    println!("Removing seeded read test fixtures...");
    println!();

    let summary = harness::cleanup_read_fixtures(&client).await?;

    for action in &summary.actions {
        println!("  [cleanup] {action}");
    }

    println!();
    println!("Cleanup complete.");
    println!("  Actions performed: {}", summary.actions.len());

    Ok(())
}
