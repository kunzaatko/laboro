use clap::{Parser, Subcommand};

use crate::mcp_server;

/// Top-level CLI for the Zotero MCP server and indexing pipeline.
#[derive(Parser)]
#[command(name = "zotero-mcp")]
#[command(about = "MCP server and RAG indexing pipeline for Zotero")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Available top-level subcommands.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Serve the MCP server over stdio.
    Mcp,
    /// Manage the RAG index.
    #[command(subcommand)]
    Index(IndexCommand),
}

/// Subcommands for the `index` command.
#[derive(Subcommand)]
pub(crate) enum IndexCommand {
    /// Add items to the index.
    Add {
        /// Add all items under a Zotero collection key.
        #[arg(long)]
        collection: Option<String>,
        /// Add a single Zotero item key.
        #[arg(long)]
        item: Option<String>,
        /// Add all indexed content.
        #[arg(long)]
        all: bool,
    },
    /// Resync the local index-state ledger.
    Sync,
}

/// Selector for which content the `index add` command should operate on.
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) enum IndexSelector {
    /// All items beneath a collection.
    Collection(String),
    /// A single item.
    Item(String),
    /// Everything.
    All,
}

impl IndexSelector {
    /// Build a selector from mutually exclusive CLI flags, returning an error
    /// when no selector or more than one is provided.
    pub(crate) fn from_args(collection: Option<String>, item: Option<String>, all: bool) -> anyhow::Result<Self> {
        match (collection, item, all) {
            (Some(key), None, false) => Ok(IndexSelector::Collection(key)),
            (None, Some(key), false) => Ok(IndexSelector::Item(key)),
            (None, None, true) => Ok(IndexSelector::All),
            _ => Err(anyhow::anyhow!("exactly one of --collection, --item, or --all must be provided")),
        }
    }
}

/// Run the MCP server until the transport closes.
pub(crate) async fn run_mcp() -> anyhow::Result<()> {
    mcp_server::serve().await
}

/// Add the selected items to the index.
pub(crate) async fn run_index_add(selector: IndexSelector) -> anyhow::Result<()> {
    println!("index add: {selector:?}");
    Ok(())
}

/// Resync the index-state ledger with Zotero.
pub(crate) async fn run_index_sync() -> anyhow::Result<()> {
    println!("sync not yet implemented");
    Ok(())
}
