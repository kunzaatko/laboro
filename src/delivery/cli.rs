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

use anyhow::Context as _;
use clap::{CommandFactory as _, Parser, Subcommand};

use super::mcp;
use crate::config::{ConfigSource, ResolvedConfig};
use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::enrich::Enricher;
use crate::semantic::eval;
use crate::semantic::extract::{ExtractPlan, ExtractService, OutcomeKind, SelectorUnion, TargetStatus};
use crate::semantic::lock::IndexLock;
use crate::semantic::qdrant::QdrantStore;
use crate::semantic::search::SearchMode;
use crate::semantic::sync;
use crate::text::safe_text;
use crate::zotero::driver::{TransportEnablement, ZoteroDriver};

/// Top-level CLI for the Zotero MCP server and indexing pipeline.
#[derive(Parser)]
#[command(name = "laboro")]
#[command(about = "Zotero research workflows over MCP, with a semantic index of your library's PDFs")]
pub(crate) struct Cli {
    /// Configuration file; omit to use ~/.config/laboro/config.toml or the platform configuration
    /// directory (`laboro config path` shows which). Without any file, built-in defaults apply.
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
    /// Create and locate the configuration file.
    #[command(subcommand)]
    Config(ConfigCommand),
}

/// Subcommands for the `config` command.
#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    /// Print a complete, commented default configuration to stdout, for example
    /// `laboro config init > ~/.config/laboro/config.toml`.
    Init,
    /// Print the configuration file that would be loaded and the cache directory.
    Path,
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
    /// Extract, chunk, enrich (when configured), embed and write points for the selected attachments.
    /// `--all` also removes points of attachments no longer in the library.
    Sync(SyncArgs),
    /// Recreate the Qdrant collection, then sync the whole library.
    Rebuild,
    /// Measure retrieval quality for a TOML query file (reads only: no lock, no writes).
    Eval(EvalArgs),
}

/// Arguments of `index eval`.
#[derive(clap::Args, Debug)]
pub(crate) struct EvalArgs {
    /// TOML file of `[[query]]` tables (`text`, `item_key` or `attachment_key`, `pages`, optional
    /// `contains` and `kind`).
    #[arg(long, value_name = "FILE")]
    pub(crate) queries: std::path::PathBuf,
    /// Hits retrieved per query; also the largest rank that counts.
    #[arg(long, default_value_t = eval::DEFAULT_LIMIT, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) limit: u64,
    /// Retrieval mode; overrides `[search].mode`.
    #[arg(long, value_enum)]
    pub(crate) mode: Option<SearchMode>,
    /// Print the report as JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `index sync`.
#[derive(clap::Args, Debug)]
pub(crate) struct SyncArgs {
    #[command(flatten)]
    pub(crate) selectors: IndexSelectors,
    /// Allow `--all` to delete a large share of the indexed attachments.
    #[arg(long)]
    pub(crate) force: bool,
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
    /// List targets and their planned actions without writing anything.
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
    // Serve dynamic shell completions (the COMPLETE env protocol) before any
    // argument parsing. Homebrew's `shell_parameter_format: :clap` invokes the
    // bare binary with COMPLETE=<shell> set and reads the script from stdout;
    // `complete()` exits the process when the variable is present, so normal
    // runs are unaffected. Must run before anything writes to stdout.
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();

    let cli = Cli::parse();
    let source = cli.config.map_or(ConfigSource::Default, ConfigSource::Explicit);
    let result = match cli.command {
        Command::Mcp => run_mcp(source).await,
        Command::Index(IndexCommand::Extract(selectors)) => run_index_extract(source, selectors).await,
        Command::Index(IndexCommand::Sync(args)) => run_index_sync(source, args).await,
        Command::Index(IndexCommand::Rebuild) => run_index_rebuild(source).await,
        Command::Index(IndexCommand::Eval(args)) => run_index_eval(source, args).await,
        Command::Config(ConfigCommand::Init) => {
            print!("{}", crate::config::SAMPLE_TOML);
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Config(ConfigCommand::Path) => Ok(run_config_path(source)),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `config path`: the configuration file discovery selects (or the candidates) and the cache directory.
fn run_config_path(source: ConfigSource) -> std::process::ExitCode {
    match &source {
        ConfigSource::Explicit(path) => {
            let state = if path.is_file() {
                ""
            } else {
                " (missing)"
            };
            println!("config file: {}{state}", path.display());
        }
        ConfigSource::Default => match crate::config::discovered_config_path() {
            Some(path) => println!("config file: {}", path.display()),
            None => {
                println!("config file: none, using built-in defaults; looked for:");
                for candidate in crate::config::config_candidates() {
                    println!("  {}", candidate.display());
                }
            }
        },
    }
    match load_config(source) {
        Ok(resolved) => {
            println!("cache dir:   {}", resolved.storage().cache_dir.display());
            std::process::ExitCode::SUCCESS
        }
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
    let _lock = write_lock(&resolved, selectors.dry_run)?;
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

/// The advisory lock held by writing commands; dry runs take none.
fn write_lock(resolved: &ResolvedConfig, dry_run: bool) -> anyhow::Result<Option<IndexLock>> {
    Ok(if dry_run {
        None
    } else {
        Some(IndexLock::acquire(&resolved.storage().cache_dir)?)
    })
}

/// `index sync`: converge the collection to the selected part of the library.
async fn run_index_sync(source: ConfigSource, args: SyncArgs) -> anyhow::Result<std::process::ExitCode> {
    let selectors = args.selectors.union();
    selectors.require_selection()?;
    sync_collection(source, &selectors, args.selectors.dry_run, args.force, false).await
}

/// `index eval`: run a query file through the `zotero_semantic_search` path and report metrics.
async fn run_index_eval(source: ConfigSource, args: EvalArgs) -> anyhow::Result<std::process::ExitCode> {
    let text = std::fs::read_to_string(&args.queries)
        .with_context(|| format!("failed to read query file {}", args.queries.display()))?;
    let queries = eval::parse_queries(&text)?;
    let resolved = load_config(source)?;
    let searcher = mcp::server::semantic_search(&resolved).map_err(anyhow::Error::msg)?;
    let report = eval::run(&searcher, &queries, args.limit, args.mode).await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.table());
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// `index rebuild`: recreate the collection, then sync the whole library.
async fn run_index_rebuild(source: ConfigSource) -> anyhow::Result<std::process::ExitCode> {
    sync_collection(source, &SelectorUnion::new(&[], &[], true), false, false, true).await
}

async fn sync_collection(
    source: ConfigSource,
    selectors: &SelectorUnion,
    dry_run: bool,
    force: bool,
    rebuild: bool,
) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    let embedding = resolved.embedding()?;
    let _lock = write_lock(&resolved, dry_run)?;
    let store = QdrantStore::new(&resolved.qdrant(), resolved.qdrant_api_key()?)?;
    // Dry runs never contact the embedding endpoint, so they do not need its key.
    let embedder = if dry_run {
        None
    } else {
        Some(EmbeddingClient::new(&embedding, resolved.embedding_api_key()?)?)
    };
    let service = extract_service(&resolved, !dry_run).await?;
    let mineru = resolved.mineru();
    let chunking = resolved.chunking();
    let enrichment = resolved.enrichment();
    let search = resolved.search();
    // Dry runs send no chat requests, so they do not need the enrichment key either.
    let enricher = match (&enrichment, dry_run) {
        (Some(config), false) => {
            Some(Enricher::new(config, resolved.enrichment_api_key()?, &resolved.storage().cache_dir)?)
        }
        _ => None,
    };
    let settings = sync::Settings {
        library: resolved.library_identity(),
        embedding: &embedding,
        mineru: &mineru,
        chunking: &chunking,
        enrichment: enrichment.as_ref(),
        keyword: &search.keyword,
    };
    let mode = match &embedder {
        None => sync::Mode::DryRun,
        Some(embedder) => sync::Mode::Write {
            embedder,
            enricher: enricher.as_ref(),
            force,
            rebuild,
        },
    };
    let summary = sync::run(&service, &store, &settings, selectors, mode, |line| {
        if dry_run {
            println!("{line}");
        } else {
            eprintln!("{line}");
        }
    })
    .await?;
    if dry_run {
        println!("{}", summary.line(true));
    } else {
        eprintln!("{}", summary.line(false));
    }
    Ok(exit_code(summary.is_failure()))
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
    Ok(ExtractService::new(
        source,
        resolved.storage().cache_dir.clone(),
        resolved.mineru(),
        resolved.chunking(),
        mineru_key,
    )?)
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
