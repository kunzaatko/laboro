mod chunking;
mod cli;
mod indexer;
mod ingest;
mod integrations;
mod library_tools;
mod mcp_server;
mod ocr;
mod retrieval;
mod storage;
mod zotero_client;
mod zotero_driver;
mod zotero_read_service;
mod zotero_service;
mod zotero_write_service;

#[cfg(test)]
mod routing_boundary_tests;

use anyhow::Result;
use clap::Parser;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = cli::Cli::parse();

    match cli.command {
        cli::Command::Mcp => cli::run_mcp().await,
        cli::Command::Index(index) => match index {
            cli::IndexCommand::Add {
                collection,
                item,
                all,
            } => {
                let selector = cli::IndexSelector::from_args(collection, item, all)?;
                cli::run_index_add(selector).await
            }
            cli::IndexCommand::Sync => cli::run_index_sync().await,
        },
    }
}
