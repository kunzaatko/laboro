//! CLI argument parsing and subcommand dispatch.
//!
//! This module owns the top-level `Cli` parser, the `Command` /
//! `IndexCommand` subcommands, and the `index extract` selector grammar:
//! repeatable set semantics for `--collection`/`--item` with optional `--all`
//! and `--dry-run`, and the exit-code mapping (0 = success, 1 = a target
//! failed; Clap itself exits 2 for usage/parsing errors).
//!
//! This is the delivery boundary for command-line behavior: `main.rs` parses
//! via [`Cli::parse`] and dispatches through the `run_*` helpers. MCP server
//! startup lives in [`super::mcp::server`].

use clap::{Parser, Subcommand};

use super::mcp;
use crate::config::{ConfigSource, ResolvedConfig};
use crate::semantic::extract::{ExtractPlan, ExtractService, OutcomeKind, SelectorUnion, TargetStatus};
use crate::text::safe_text;
use crate::zotero::driver::{TransportEnablement, ZoteroDriver};

/// Top-level CLI for the Zotero MCP server and indexing pipeline.
#[derive(Parser)]
#[command(name = "zotero-mcp")]
#[command(about = "MCP server and RAG indexing pipeline for Zotero")]
pub(crate) struct Cli {
    /// Explicit configuration file; omit to use the platform default
    /// (absent platform default is valid and means built-in defaults).
    #[arg(long = "config", value_name = "PATH", global = true)]
    pub(crate) config: Option<std::path::PathBuf>,
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Available top-level subcommands.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Serve the MCP server over stdio.
    Mcp,
    /// Manage the semantic index.
    #[command(subcommand)]
    Index(IndexCommand),
}

/// Subcommands for the `index` command.
///
/// `--collection` and `--item` are repeatable (set union) and `--all` is
/// optional; at least one selector is required.
#[derive(Subcommand)]
pub(crate) enum IndexCommand {
    /// Extract attachments through the MinerU server into cached result ZIPs
    /// (no embedding or vector writes).
    Extract(IndexSelectors),
    /// Synchronize the semantic index (not yet available).
    Sync(IndexSelectors),
}

/// Repeatable selector flags shared by the index subcommands.
#[derive(clap::Args, Debug)]
pub(crate) struct IndexSelectors {
    /// Include descendants of an exactly named Zotero collection (repeatable).
    #[arg(long = "collection", value_name = "COLLECTION_NAME")]
    pub(crate) collection: Vec<String>,
    /// Include one Zotero item by key or exact normalized title (repeatable).
    #[arg(long = "item", value_name = "TITLE_OR_KEY")]
    pub(crate) item: Vec<String>,
    /// Include all items in the configured library.
    #[arg(long)]
    pub(crate) all: bool,
    /// List targets and their cache status without extracting.
    #[arg(long = "dry-run")]
    pub(crate) dry_run: bool,
}

impl IndexSelectors {
    /// Converts the repeats into the deduplicated selector union.
    fn union(&self) -> SelectorUnion {
        SelectorUnion::new(&self.collection, &self.item, self.all)
    }
}

/// Parses the command line, dispatches to the selected command, and maps the
/// outcome to a process exit code (errors are reported on stderr).
pub(crate) async fn run() -> std::process::ExitCode {
    let cli = Cli::parse();
    let source = cli.config.map_or(ConfigSource::Default, ConfigSource::Explicit);
    let result = match cli.command {
        Command::Mcp => run_mcp(source).await,
        Command::Index(IndexCommand::Extract(selectors)) => run_index_extract(source, selectors).await,
        Command::Index(IndexCommand::Sync(_)) => {
            Err(anyhow::anyhow!("index sync is being reimplemented (simplify-semantic-index-mvp task 4.5)"))
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Loads one typed configuration for an invocation.
fn load_config(source: ConfigSource) -> anyhow::Result<ResolvedConfig> {
    Ok(crate::config::load(source)?)
}

/// Run the MCP server until the transport closes.
async fn run_mcp(source: ConfigSource) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    mcp::serve(resolved).await?;
    Ok(std::process::ExitCode::SUCCESS)
}

/// Extract selected attachments through the configured MinerU server.
///
/// `--dry-run` only lists targets and their cache status. Delivery renders
/// safe summary facts and maps failures to the exit code (0 = all targets
/// extracted, cached or skipped; 1 = at least one failure).
async fn run_index_extract(source: ConfigSource, selectors: IndexSelectors) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    let service = extract_service(&resolved, !selectors.dry_run).await?;
    let plan = service.plan(&selectors.union()).await?;
    print!("{}", render_plan(&plan));
    if selectors.dry_run {
        return Ok(exit_code(plan.has_failures()));
    }
    if plan.needs_extraction() {
        service.ensure_server().await?;
    }
    let cancel = tokio_util::sync::CancellationToken::new();
    let signal = cancel.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let outcomes = service
        .execute(plan, &cancel, |outcome| {
            eprintln!(
                "index: progress: {:?} {}/{}: {}",
                outcome.kind,
                outcome.parent_key,
                outcome.attachment_key,
                safe_text(&outcome.message),
            );
        })
        .await;
    listener.abort();
    let failed = outcomes.iter().filter(|outcome| outcome.kind == OutcomeKind::Failed).count();
    let extracted = outcomes.iter().filter(|outcome| outcome.kind == OutcomeKind::Extracted).count();
    println!("index: extracted={extracted} failed={failed} total={}", outcomes.len());
    Ok(exit_code(failed > 0))
}

fn exit_code(failed: bool) -> std::process::ExitCode {
    if failed {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

async fn extract_service(
    resolved: &ResolvedConfig,
    with_mineru_key: bool,
) -> anyhow::Result<ExtractService<ZoteroDriver>> {
    use secrecy::ExposeSecret;
    let secret = resolved.zotero_api_key()?.map(|secret| secret.expose_secret().to_owned());
    let source = ZoteroDriver::new(&resolved.zotero_capability_value(secret), TransportEnablement::all()).await?;
    // Dry runs never contact MinerU, so they do not require its key.
    let mineru_key = if with_mineru_key {
        resolved.mineru_api_key()?
    } else {
        None
    };
    Ok(ExtractService::new(source, resolved.storage().cache_dir.clone(), resolved.mineru(), mineru_key)?)
}

fn safe_filename(value: &str) -> String {
    safe_text(value.rsplit(['/', '\\', ':']).next().unwrap_or("(unknown)"))
}

/// Renders one line per target. No raw local paths, secrets, or control
/// sequences are included.
fn render_plan(plan: &ExtractPlan) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    for row in &plan.rows {
        if let Some(selector) = &row.selector {
            let _ = writeln!(output, "! lookup_failed selector={}", safe_text(selector));
            continue;
        }
        let (marker, status) = match row.status {
            TargetStatus::Cached => ("=", "cached".to_owned()),
            TargetStatus::NeedsExtraction(source) => ("+", format!("needs_extraction source={source}")),
            TargetStatus::Skipped => ("-", "skipped".to_owned()),
            TargetStatus::Unavailable(reason) => ("!", format!("unavailable reason={reason}")),
        };
        let _ = writeln!(
            output,
            "{marker} {status} parent={} ({}) attachment={} ({}) filename={} bytes={}",
            row.parent_key,
            safe_text(row.parent_title.as_deref().unwrap_or("(untitled)")),
            row.attachment_key,
            safe_text(row.attachment_title.as_deref().unwrap_or("(untitled)")),
            row.filename.as_deref().map(safe_filename).unwrap_or_else(|| "unknown".into()),
            row.byte_length.map(|value| value.to_string()).unwrap_or_else(|| "unknown".into()),
        );
    }
    let count = |wanted: fn(&TargetStatus) -> bool| plan.rows.iter().filter(|row| wanted(&row.status)).count();
    let _ = writeln!(
        output,
        "Totals: targets={} cached={} needs_extraction={} skipped={} unavailable={}",
        plan.rows.len(),
        count(|status| matches!(status, TargetStatus::Cached)),
        count(|status| matches!(status, TargetStatus::NeedsExtraction(_))),
        count(|status| matches!(status, TargetStatus::Skipped)),
        count(|status| matches!(status, TargetStatus::Unavailable(_))),
    );
    output
}

#[cfg(test)]
mod delivery_contract_tests {
    use super::*;

    #[test]
    fn current_help_uses_collection_names_and_item_titles_not_only_keys() {
        use clap::CommandFactory;
        let mut command = Cli::command();
        let extract =
            command.find_subcommand_mut("index").expect("index").find_subcommand_mut("extract").expect("extract");
        let help = extract.render_long_help().to_string();
        assert!(help.contains("COLLECTION_NAME"));
        assert!(help.contains("TITLE_OR_KEY"));
        assert!(help.contains("--dry-run"));
    }

    /// Selector repeats collapse into one union (set semantics).
    #[test]
    fn union_semantics_collapse_repeats() {
        let union = SelectorUnion::new(&["a".to_owned(), "a".to_owned(), "b".to_owned()], &["k".to_owned()], false);
        assert_eq!(union.collections, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(union.items, vec!["k".to_owned()]);
        assert!(!union.all);
    }
}
