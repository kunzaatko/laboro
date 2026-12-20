//! CLI argument parsing and subcommand dispatch.
//!
//! This module owns the top-level `Cli` parser, the `Command` /
//! `IndexCommand` / `ItemCommand` subcommands, and the `index extract` selector grammar:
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
use super::output::{self, Concurrency, ConfigSummary, Reporter, Stream, Work, summary_table};
use super::status;
use super::usage as spend;
use crate::config::{ConfigSource, McpTransport, ResolvedConfig};
use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::embedding_cache::EmbeddingCache;
use crate::semantic::enrich::Enricher;
use crate::semantic::eval;
use crate::semantic::extract::{ExtractPlan, ExtractService, OutcomeKind, SelectorUnion, TargetStatus};
use crate::semantic::lock::IndexLock;
use crate::semantic::profiles::VectorKind;
use crate::semantic::progress::{Change, Level, NoProgress, Progress, Row, Step, TargetWeight};
use crate::semantic::qdrant::QdrantStore;
use crate::semantic::search::{SearchHit, SemanticFilters};
use crate::semantic::sync;
use crate::semantic::usage::Ledger;
use crate::semantic::usage_log::{Context as LogContext, UsageLog};
use crate::text::safe_text;
use crate::zotero::driver::{TransportEnablement, WriteBackend, ZoteroDriver};
use crate::zotero::indexing_source::ItemSelector;
use crate::zotero::local_write::LocalKeyStore;
use crate::zotero::translation::cache::TranslationCache;
use crate::zotero::translation::client::TranslatorClient;
use crate::zotero::translation::operation::{
    self, EnrichRequest, EnrichResult, EnrichStatus, EnrichTarget, LookupRequest, LookupResult, LookupStatus,
    PdfReport, PdfStatus, Phase, Report,
};

/// Top-level CLI for the Zotero MCP server and indexing pipeline.
#[derive(Parser)]
#[command(name = "laboro", version, propagate_version = true)]
#[command(about = "Zotero research workflows over MCP, with a semantic index of your library's PDFs")]
pub(crate) struct Cli {
    /// Configuration file; omit to use ~/.config/laboro/config.toml or the platform configuration
    /// directory (`laboro config path` shows which). Without any file, built-in defaults apply.
    #[arg(long = "config", value_name = "PATH", global = true)]
    pub(crate) config: Option<std::path::PathBuf>,
    /// More logs on stderr: `-v` warnings, `-vv` info, `-vvv` debug, `-vvvv` trace. `RUST_LOG`,
    /// when set, decides alone.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub(crate) verbose: u8,
    /// Only problems and results: no configuration header, progress, notes or summary on stderr.
    /// Errors, warnings, failures and the output on stdout stay.
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub(crate) quiet: bool,
    /// When to use colours on stdout, stderr and in logs; `auto` colours terminals unless
    /// `NO_COLOR` is set.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = output::ColorChoice::Auto, global = true)]
    pub(crate) color: output::ColorChoice,
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Available top-level subcommands.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Serve the MCP server over stdio, or over Streamable HTTP on a loopback address.
    Mcp(McpArgs),
    /// Manage the semantic index.
    #[command(subcommand)]
    Index(IndexCommand),
    /// Add items by identifier and fill missing metadata through the Zotero translation server.
    #[command(subcommand)]
    Item(ItemCommand),
    /// Create and locate the configuration file.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Manage Laboro's access to the running Zotero.
    #[command(subcommand)]
    Zotero(ZoteroCommand),
    /// Sum the usage log (<cache_dir>/usage.jsonl): requests, tokens and costs of indexing by index,
    /// vector and endpoint, of searches by profile and endpoint, and per endpoint, priced with the
    /// configured prices. Reads only the log.
    Usage(UsageArgs),
}

/// Arguments of `mcp`.
#[derive(clap::Args, Debug)]
pub(crate) struct McpArgs {
    /// How the server is reached. Overrides `[mcp].transport`.
    #[arg(long, value_enum, value_name = "TRANSPORT")]
    pub(crate) transport: Option<McpTransport>,
    /// The loopback address and port the HTTP transport listens on, such as `127.0.0.1:23120` or
    /// `[::1]:23120`. Overrides `[mcp].bind`; remote addresses are refused, since the server has
    /// no authentication.
    #[arg(long, value_name = "ADDR")]
    pub(crate) bind: Option<std::net::SocketAddr>,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// The `--write-backend` flag of the writing commands. Only the user chooses where writes go; no
/// MCP tool takes a backend.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct WriteBackendArg {
    /// Where writes go: `auto` (the local Zotero API when Zotero 10 or later runs and Laboro may
    /// write there, else the web API), `local` (never the web API) or `web` (never the local API).
    /// Overrides `[zotero].write_backend`; for `mcp`, for the whole server session.
    #[arg(long = "write-backend", value_name = "BACKEND", value_parser = write_backend_parser())]
    pub(crate) write_backend: Option<WriteBackend>,
}

impl WriteBackendArg {
    /// The flag, else `[zotero].write_backend`.
    fn resolve(&self, resolved: &ResolvedConfig) -> WriteBackend {
        self.write_backend.unwrap_or(resolved.zotero_write_backend())
    }
}

fn write_backend_parser() -> impl clap::builder::TypedValueParser<Value = WriteBackend> {
    use clap::builder::TypedValueParser as _;
    clap::builder::PossibleValuesParser::new(WriteBackend::NAMES).try_map(|value| value.parse::<WriteBackend>())
}

/// Subcommands for the `zotero` command.
#[derive(Subcommand)]
pub(crate) enum ZoteroCommand {
    /// Ask the running Zotero for a local API key that lets Laboro write through the local API,
    /// and store it, without writing anything. Zotero shows a prompt: "Always Allow" stores a key
    /// for this Zotero; "Allow" grants one write session only. Nothing is asked when a key is
    /// already stored.
    Authorize(AuthorizeArgs),
}

/// Arguments of `zotero authorize`.
#[derive(clap::Args, Debug)]
pub(crate) struct AuthorizeArgs {
    /// Delete the stored key of the running Zotero instead (revoke it in Zotero's settings too, to
    /// withdraw the access).
    #[arg(long)]
    pub(crate) forget: bool,
}

/// Arguments of `usage`.
#[derive(clap::Args, Debug)]
pub(crate) struct UsageArgs {
    /// Only lines from this date (YYYY-MM-DD, UTC) or RFC 3339 time on.
    #[arg(long, value_name = "DATE")]
    pub(crate) since: Option<String>,
    /// Print the sums as JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Subcommands for the `item` command. `add` and `enrich` preview by default; `--apply` writes
/// through the selected write backend (`--write-backend`, `[zotero].write_backend`).
#[derive(Subcommand)]
pub(crate) enum ItemCommand {
    /// Look up DOIs, ISBNs, PMIDs or arXiv IDs and add those the library lacks (with --apply).
    Add(ItemAddArgs),
    /// Fill empty fields of library items from their DOI, ISBN, PMID or arXiv ID (with --apply).
    Enrich(ItemEnrichArgs),
    /// List the selected items (all without selectors): key, citation key, item type, year and
    /// title per item, or with --json their full Zotero data for jq. Reads only.
    List(ItemListArgs),
}

/// Arguments of `item list`.
#[derive(clap::Args, Debug)]
pub(crate) struct ItemListArgs {
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// Print a JSON array of the items' Zotero `data` objects (every field, Zotero's names).
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `item add`.
#[derive(clap::Args, Debug)]
pub(crate) struct ItemAddArgs {
    /// DOIs, ISBNs, PMIDs or arXiv IDs: bare, prefixed (doi:, ISBN, PMID:, arXiv:) or as doi.org and
    /// arxiv.org URLs.
    #[arg(value_name = "IDENTIFIER", required = true)]
    pub(crate) identifiers: Vec<String>,
    /// Create the items and attach an open-access PDF to each; without it nothing is written or
    /// downloaded.
    #[arg(long)]
    pub(crate) apply: bool,
    /// Also create items whose identifier the library already holds.
    #[arg(long)]
    pub(crate) allow_duplicate: bool,
    /// Put the created items into these collections (collection keys; one or more values,
    /// repeatable).
    #[arg(long = "collection", value_name = "KEY", num_args = 1..)]
    pub(crate) collections: Vec<String>,
    /// Tag the created items (one or more values; repeatable).
    #[arg(long = "tag", value_name = "TAG", num_args = 1..)]
    pub(crate) tags: Vec<String>,
    /// Ask the translation server again instead of using cached answers.
    #[arg(long)]
    pub(crate) refresh: bool,
    /// Print the structured result as JSON.
    #[arg(long)]
    pub(crate) json: bool,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// Arguments of `item enrich`: identifiers and the index selectors, at least one of them.
#[derive(clap::Args, Debug)]
pub(crate) struct ItemEnrichArgs {
    /// Enrich the library item that carries this DOI, ISBN, PMID or arXiv ID (repeatable).
    #[arg(value_name = "IDENTIFIER")]
    pub(crate) identifiers: Vec<String>,
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// Write the filled fields and attach an open-access PDF to items without one; without it
    /// nothing is written or downloaded.
    #[arg(long)]
    pub(crate) apply: bool,
    /// Ask the translation server again instead of using cached answers.
    #[arg(long)]
    pub(crate) refresh: bool,
    /// Print the structured result as JSON.
    #[arg(long)]
    pub(crate) json: bool,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// Subcommands for the `config` command.
#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    /// Print a complete, commented default configuration to stdout, for example
    /// `laboro config init > ~/.config/laboro/config.toml`.
    Init,
    /// Print the configuration file that would be loaded and the cache directory.
    Path,
    /// Load the configuration without contacting any service; print `ok` or the error.
    Check,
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
    /// Extract, chunk, enrich (when configured), embed and write points for the selected attachments
    /// and items in every configured index (or those named by `--index`). `--all` also removes
    /// points of attachments and items no longer in the library.
    Sync(SyncArgs),
    /// Delete and re-index the selected attachments and items in every configured index (or those
    /// named by `--index`), keeping the points outside the selection. A collection whose vectors
    /// differ from the configuration is recreated, which removes the points outside the selection:
    /// that needs `--force` (with `--all`, only for a large share).
    Rebuild(SyncArgs),
    /// Measure retrieval quality of one or more retrieval profiles for a TOML query file (reads
    /// only: no lock, no writes).
    Eval(EvalArgs),
    /// Run a retrieval profile for one query and print the hits (reads only: no lock, no writes).
    Search(SearchArgs),
    /// Report the configuration, Qdrant, library coverage per index and caches (reads only: no
    /// lock, never contacts MinerU or an embedding endpoint). Defaults to `--all`.
    Status(StatusArgs),
}

/// The repeatable `--index` flag.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct IndexNames {
    /// Restrict to these configured indexes (repeatable); default every index.
    #[arg(long = "index", value_name = "NAME")]
    pub(crate) index: Vec<String>,
}

/// Arguments of `index search`.
#[derive(clap::Args, Debug)]
pub(crate) struct SearchArgs {
    /// The query text.
    pub(crate) query: String,
    /// Retrieval profile; default `[retrieval].default`.
    #[arg(long, value_name = "NAME")]
    pub(crate) profile: Option<String>,
    /// Hits to return.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) limit: u64,
    /// A filter object as `zotero_semantic_search` takes it, e.g.
    /// `{"must": [{"key": "year", "range": {"gte": 2020}}]}` (see `laboro://docs/semantic/filtering`).
    #[arg(long, value_name = "JSON")]
    pub(crate) filter: Option<String>,
    /// Print the hits as `zotero_semantic_search` returns them, as JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `index status`.
#[derive(clap::Args, Debug)]
pub(crate) struct StatusArgs {
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    #[command(flatten)]
    pub(crate) indexes: IndexNames,
    /// Print the report as JSON on stdout.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `index eval`.
#[derive(clap::Args, Debug)]
pub(crate) struct EvalArgs {
    /// TOML file of `[[query]]` tables (`text`, `item_key` or `attachment_key`, `pages`, optional
    /// `contains`, `grade`, `kind`, `element`, `split` and `[[query.relevant]]` passages).
    #[arg(long, value_name = "FILE")]
    pub(crate) queries: std::path::PathBuf,
    /// The queries to run: those of `split = "dev"` (the default for a query), of `test`, or all.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) split: eval::Splits,
    /// Hits retrieved per query; also the largest rank that counts.
    #[arg(long, default_value_t = eval::DEFAULT_LIMIT, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) limit: u64,
    /// Retrieval profile to measure (repeatable); default `[retrieval].default`.
    #[arg(long, value_name = "NAME", conflicts_with = "all_profiles")]
    pub(crate) profile: Vec<String>,
    /// Measure every configured profile.
    #[arg(long)]
    pub(crate) all_profiles: bool,
    /// Print the reports as JSON, `{profile: report}`.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `index sync` and `index rebuild`.
#[derive(clap::Args, Debug)]
pub(crate) struct SyncArgs {
    #[command(flatten)]
    pub(crate) selectors: IndexSelectors,
    #[command(flatten)]
    pub(crate) indexes: IndexNames,
    /// Allow `--all` to delete a large share of the indexed attachments, and `rebuild` to recreate
    /// a collection although that removes the points outside the selection.
    #[arg(long)]
    pub(crate) force: bool,
}

/// Repeatable selector flags shared by the index subcommands, plus `--dry-run`.
#[derive(clap::Args, Debug)]
pub(crate) struct IndexSelectors {
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// List targets and their planned actions without writing anything.
    #[arg(long = "dry-run")]
    pub(crate) dry_run: bool,
}

/// The repeatable selector flags.
#[derive(clap::Args, Debug)]
pub(crate) struct IndexScope {
    /// Include Zotero collections, with their subcollections, by key or exact name (one or more
    /// values; repeatable).
    #[arg(long = "collection", value_name = "NAME_OR_KEY", num_args = 1..)]
    pub(crate) collection: Vec<String>,
    /// Include Zotero items by key, citation key or exact normalized title (one or more values;
    /// repeatable).
    #[arg(long = "item", value_name = "TITLE_OR_KEY", num_args = 1..)]
    pub(crate) item: Vec<String>,
    /// Include all items in the configured library.
    #[arg(long)]
    pub(crate) all: bool,
}

impl IndexSelectors {
    /// Converts the repeats into the deduplicated selector union.
    fn union(&self) -> SelectorUnion {
        self.scope.union()
    }
}

impl IndexScope {
    /// Converts the repeats into the deduplicated selector union. A value holding several lines
    /// (a quoted `"$(jq -r …)"`) counts as one value per non-empty line.
    fn union(&self) -> SelectorUnion {
        SelectorUnion::new(&lines(&self.collection), &lines(&self.item), self.all)
    }
}

/// Splits values on newlines, trimming each line and dropping empty ones.
fn lines(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|value| value.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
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
    output::init(cli.color, cli.quiet, cli.verbose);
    let source = cli.config.map_or(ConfigSource::Default, ConfigSource::Explicit);
    let result = match cli.command {
        Command::Mcp(args) => run_mcp(source, args).await,
        Command::Index(IndexCommand::Extract(selectors)) => run_index_extract(source, selectors).await,
        Command::Index(IndexCommand::Sync(args)) => run_index_sync(source, args, false).await,
        Command::Index(IndexCommand::Rebuild(args)) => run_index_sync(source, args, true).await,
        Command::Index(IndexCommand::Eval(args)) => run_index_eval(source, args).await,
        Command::Index(IndexCommand::Search(args)) => run_index_search(source, args).await,
        Command::Index(IndexCommand::Status(args)) => run_index_status(source, args).await,
        Command::Item(ItemCommand::Add(args)) => run_item_add(source, args).await,
        Command::Item(ItemCommand::Enrich(args)) => run_item_enrich(source, args).await,
        Command::Item(ItemCommand::List(args)) => run_item_list(source, args).await,
        Command::Config(ConfigCommand::Init) => {
            print!("{}", crate::config::SAMPLE_TOML);
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Config(ConfigCommand::Path) => Ok(run_config_path(source)),
        Command::Config(ConfigCommand::Check) => run_config_check(source),
        Command::Zotero(ZoteroCommand::Authorize(args)) => run_zotero_authorize(source, args).await,
        Command::Usage(args) => run_usage(source, args).await,
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{}", output::log(Level::Error, &format!("{error:#}"), Stream::Stderr));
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
            Some(path) => {
                let origin = if crate::config::config_dir_override().is_some() {
                    format!(" (from {})", crate::config::CONFIG_DIR_ENV)
                } else {
                    String::new()
                };
                println!("config file: {}{origin}", path.display());
            }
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
            let origin = if std::env::var_os(crate::config::CACHE_DIR_ENV).is_some_and(|value| !value.is_empty()) {
                format!(" (from {})", crate::config::CACHE_DIR_ENV)
            } else {
                String::new()
            };
            println!("cache dir:   {}{origin}", resolved.storage().cache_dir.display());
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", output::log(Level::Error, &format!("{error:#}"), Stream::Stderr));
            std::process::ExitCode::FAILURE
        }
    }
}

/// `config check`: loads and resolves the configuration; the error, if any, is reported by `run`.
fn run_config_check(source: ConfigSource) -> anyhow::Result<std::process::ExitCode> {
    let file = config_file(&source);
    load_config(source)?;
    let file = file.map_or_else(|| "built-in defaults".to_owned(), |path| path.display().to_string());
    println!("{file}: ok");
    Ok(std::process::ExitCode::SUCCESS)
}

/// Loads one typed configuration for an invocation.
fn load_config(source: ConfigSource) -> anyhow::Result<ResolvedConfig> {
    Ok(crate::config::load(source)?)
}

/// The configuration file a source loads: the explicit path, else the discovered one.
fn config_file(source: &ConfigSource) -> Option<std::path::PathBuf> {
    match source {
        ConfigSource::Explicit(path) => Some(path.clone()),
        ConfigSource::Default => crate::config::discovered_config_path(),
    }
}

/// Prints the configuration header of an index command on stderr unless `--quiet`; returns the
/// services' concurrency for the live display.
fn print_header(
    title: &str,
    file: Option<&std::path::Path>,
    resolved: &ResolvedConfig,
    profiles: Vec<String>,
) -> Concurrency {
    let summary = ConfigSummary::new(file, resolved, profiles);
    if !output::quiet() {
        eprint!("{}", summary.header(title));
    }
    summary.concurrency()
}

/// Run the MCP server until the transport closes (stdio) or Ctrl-C (HTTP).
async fn run_mcp(source: ConfigSource, args: McpArgs) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    let transport = resolved.mcp().with_overrides(args.transport, args.bind)?;
    mcp::serve(resolved, args.write_backend.write_backend, transport).await?;
    Ok(std::process::ExitCode::SUCCESS)
}

/// `zotero authorize [--forget]`: request and store a local API key ahead of the first local write,
/// or delete the stored one. Writes nothing to the library.
async fn run_zotero_authorize(source: ConfigSource, args: AuthorizeArgs) -> anyhow::Result<std::process::ExitCode> {
    use crate::zotero::local_write::Authorization;
    let resolved = load_config(source)?;
    let enablement = TransportEnablement {
        local: true,
        remote: false,
    };
    let zotero = ZoteroDriver::new(&resolved.zotero_capability_value(None), enablement)
        .await?
        .with_local_writes(LocalKeyStore::new(&resolved.storage().cache_dir));
    if !args.forget {
        eprintln!(
            "{}",
            output::log(
                Level::Note,
                "asking Zotero for local write access; answer the prompt in Zotero",
                Stream::Stderr
            )
        );
    }
    let message = match zotero.authorize_local_writes(args.forget).await? {
        Authorization::Stored => "Laboro may write through the local API of this Zotero; the key is stored",
        Authorization::AlreadyStored => {
            "a key for this Zotero is already stored; nothing was asked (`laboro zotero authorize --forget` \
             deletes it, to ask again)"
        }
        Authorization::SingleUse => {
            "Zotero granted a single-use key (\"Allow\"), which is not stored: the next write asks again; \
             choose \"Always Allow\" to store a key"
        }
        Authorization::Forgotten => {
            "the stored key of this Zotero is deleted (Zotero still lists Laboro until you revoke it in its \
             settings)"
        }
        Authorization::NothingToForget => "no key for this Zotero was stored",
    };
    println!("{message}");
    Ok(std::process::ExitCode::SUCCESS)
}

/// Extract selected attachments through the configured MinerU server.
///
/// `--dry-run` only lists targets and their cache status. Delivery renders
/// safe summary facts and maps failures to the exit code (0 = all targets
/// extracted, cached or skipped; 1 = at least one failure).
async fn run_index_extract(source: ConfigSource, selectors: IndexSelectors) -> anyhow::Result<std::process::ExitCode> {
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let concurrency = print_header("laboro index extract", file.as_deref(), &resolved, Vec::new());
    let _lock = write_lock(&resolved, selectors.dry_run)?;
    let reporter = Reporter::stderr(Work::new(concurrency));
    reporter.step(Step::ConnectingZotero);
    let service = extract_service(&resolved, !selectors.dry_run).await?;
    let plan = service.plan(&selectors.union(), &reporter).await?;
    if selectors.dry_run {
        reporter.finish();
        print!("{}", render_plan(&plan));
        return Ok(exit_code(plan.has_failures()));
    }
    reporter.suspend(|| print!("{}", render_plan(&plan)));
    if plan.needs_extraction() {
        reporter.step(Step::CheckingMineru);
        service.ensure_server().await?;
    }
    let cancel = tokio_util::sync::CancellationToken::new();
    let signal = cancel.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let started = std::time::Instant::now();
    let outcomes = service.execute(plan, &cancel, &reporter).await;
    listener.abort();
    reporter.finish();
    let count = |kind: OutcomeKind| outcomes.iter().filter(|outcome| outcome.kind == kind).count();
    let failed = count(OutcomeKind::Failed);
    let extracted = count(OutcomeKind::Extracted);
    if reporter.is_live() {
        let rows = [
            ("extracted", extracted),
            ("cached", count(OutcomeKind::Cached)),
            ("skipped", count(OutcomeKind::Skipped)),
            ("failed", failed),
            ("total", outcomes.len()),
        ];
        eprintln!("{}", summary_table(&rows, started.elapsed()));
    }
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

/// `index sync`: converge the collections to the selected part of the library; `index rebuild`:
/// re-index the selection, recreating collections whose layout differs.
async fn run_index_sync(source: ConfigSource, args: SyncArgs, rebuild: bool) -> anyhow::Result<std::process::ExitCode> {
    let selectors = args.selectors.union();
    selectors.require_selection()?;
    sync_collection(source, &selectors, &args.indexes.index, args.selectors.dry_run, args.force, rebuild).await
}

/// `index eval`: run a query file through the `zotero_semantic_search` path, once per profile, and
/// report metrics side by side.
async fn run_index_eval(source: ConfigSource, args: EvalArgs) -> anyhow::Result<std::process::ExitCode> {
    let text = std::fs::read_to_string(&args.queries)
        .with_context(|| format!("failed to read query file {}", args.queries.display()))?;
    let queries = args.split.select(eval::parse_queries(&text)?)?;
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let searcher = mcp::server::semantic_search(&resolved).map_err(anyhow::Error::msg)?;
    let profiles: Vec<String> = if args.all_profiles {
        resolved.retrieval()?.profiles.keys().cloned().collect()
    } else if args.profile.is_empty() {
        vec![resolved.retrieval()?.default.clone()]
    } else {
        args.profile.clone()
    };
    for name in &profiles {
        searcher.profile(Some(name))?;
    }
    let concurrency = print_header("laboro index eval", file.as_deref(), &resolved, profiles.clone());
    // Queries run one after another.
    let reporter = Reporter::stderr(Work::new(concurrency).targets("search", "queries"));
    let reports = eval::run(&searcher, &queries, args.limit, &profiles, &reporter).await;
    reporter.finish();
    let reports = reports?;
    let prices = resolved.price_book();
    let mut spent = Ledger::default();
    for report in &reports {
        spent.merge(&report.spent);
    }
    record_usage(resolved.usage_log(), &spent, "eval").await;
    if args.json {
        let by_profile: serde_json::Map<String, serde_json::Value> = reports
            .iter()
            .map(|report| {
                let mut value = serde_json::to_value(report)?;
                if let Some(object) = value.as_object_mut() {
                    object.insert("usage".into(), serde_json::to_value(report.spent.report(&prices))?);
                }
                Ok((report.profile.clone(), value))
            })
            .collect::<Result<_, serde_json::Error>>()?;
        println!("{}", serde_json::to_string_pretty(&by_profile)?);
    } else {
        print!("{}", eval::table(&reports, &prices));
        println!("\n{}", spend::table("spent", &spend::search_rows(&spent, &prices)));
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// Appends what a command spent to the usage log, unless `[usage].log` is false.
async fn record_usage(log: Option<UsageLog>, spent: &Ledger, command: &str) {
    if let Some(log) = log {
        log.record(spent, &LogContext::now(command, None)).await;
    }
}

/// `index search`: run one query through a profile and print the hits.
async fn run_index_search(source: ConfigSource, args: SearchArgs) -> anyhow::Result<std::process::ExitCode> {
    let filter = match &args.filter {
        Some(text) => {
            let value: serde_json::Value = serde_json::from_str(text).context("--filter is not valid JSON")?;
            Some(crate::semantic::filter::check(&value)?)
        }
        None => None,
    };
    let filters = SemanticFilters {
        filter,
        include_bibliography: false,
    };
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let searcher = mcp::server::semantic_search(&resolved).map_err(anyhow::Error::msg)?;
    let profile = searcher.profile(args.profile.as_deref())?.name.clone();
    if !args.json {
        print_header("laboro index search", file.as_deref(), &resolved, vec![profile.clone()]);
    }
    let started = std::time::Instant::now();
    let searched = searcher.search(&args.query, args.limit, &filters, Some(&profile)).await?;
    record_usage(resolved.usage_log(), &searched.spent, "search").await;
    let prices = resolved.price_book();
    let abstention = searched.abstention(&profile);
    if args.json {
        let mut output = serde_json::json!({"hits": searched.hits, "usage": searched.spent.report(&prices)});
        if let (Some(abstention), Some(object)) = (&abstention, output.as_object_mut()) {
            object.insert("summary".into(), abstention.as_str().into());
        }
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        print!("{}", render_hits(&searched.hits));
        if let Some(abstention) = &abstention {
            println!("{abstention}");
        }
        if !output::quiet() {
            eprintln!(
                "{} in {}",
                crate::format::counted(searched.hits.len() as u64, "hit"),
                crate::format::millis(started.elapsed().as_secs_f64() * 1000.0)
            );
            eprint!("{}", spend::lines("spent ", &spend::search_rows(&searched.spent, &prices)));
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// Hit excerpts shorter than this are printed whole.
const EXCERPT_CHARS: usize = 240;

/// One block per hit: rank, score, level and item, then pages and links, then a text excerpt.
fn render_hits(hits: &[SearchHit]) -> String {
    let mut out = String::new();
    for (rank, hit) in hits.iter().enumerate() {
        let title = safe_text(hit.title.as_deref().unwrap_or("(untitled)"));
        let year = hit.year.map_or_else(String::new, |year| format!(" ({year})"));
        out.push_str(&format!(
            "{:>3}. {:.4}  {}  [{}] {title}{year}\n",
            rank + 1,
            hit.score,
            hit.level.as_str(),
            hit.item_key
        ));
        if !hit.pages.is_empty() {
            let pages: Vec<String> = hit.pages.iter().map(u64::to_string).collect();
            let section = if hit.heading_path.is_empty() {
                String::new()
            } else {
                format!(", {}", safe_text(&hit.heading_path.join(" > ")))
            };
            out.push_str(&format!("     pages {}{section}\n", pages.join(", ")));
        }
        if let Some(links) = &hit.links {
            out.push_str(&format!("     {}\n", links.pages.first().unwrap_or(&links.item)));
        }
        if !hit.matched.is_empty() {
            let matched: Vec<String> = hit
                .matched
                .iter()
                .map(|element| {
                    let kind = crate::semantic::profiles::Level::of_element(element.kind).as_str();
                    format!("{kind} {}", safe_text(&element.labels.join(", "))).trim_end().to_owned()
                })
                .collect();
            out.push_str(&format!("     matched {}\n", matched.join("; ")));
        }
        let text = hit.text.as_deref().or(hit.abstract_note.as_deref()).unwrap_or_default();
        let mut excerpt: String = safe_text(text).chars().take(EXCERPT_CHARS).collect();
        if text.chars().count() > EXCERPT_CHARS {
            excerpt.push_str("...");
        }
        if !excerpt.is_empty() {
            out.push_str(&format!("     {excerpt}\n"));
        }
        out.push('\n');
    }
    out
}

/// `index status`: report the configuration, Qdrant, coverage and caches; exit 1 if a section failed.
async fn run_index_status(source: ConfigSource, args: StatusArgs) -> anyhow::Result<std::process::ExitCode> {
    let mut selectors = args.scope.union();
    if selectors.require_selection().is_err() {
        selectors.all = true;
    }
    let file = config_file(&source);
    let resolved = load_config(source)?;
    // The spinner goes to stderr on a terminal only, and never with `--json`.
    let reporter = (!args.json).then(|| Reporter::stderr(Work::default()));
    let progress: &dyn Progress = match &reporter {
        Some(reporter) => reporter,
        None => &NoProgress,
    };
    let report = status::gather(file.as_deref(), &resolved, &selectors, &args.indexes.index, progress).await;
    if let Some(reporter) = &reporter {
        reporter.finish();
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.text());
    }
    Ok(exit_code(report.is_failure()))
}

async fn sync_collection(
    source: ConfigSource,
    selectors: &SelectorUnion,
    index_names: &[String],
    dry_run: bool,
    force: bool,
    rebuild: bool,
) -> anyhow::Result<std::process::ExitCode> {
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let title = if rebuild {
        "laboro index rebuild"
    } else {
        "laboro index sync"
    };
    let concurrency = print_header(title, file.as_deref(), &resolved, Vec::new());
    let indexes = resolved.indexes(index_names)?;
    let profiles = resolved.profiles();
    let _lock = write_lock(&resolved, dry_run)?;
    let collection = indexes.first().map(|index| index.collection.as_str()).unwrap_or_default();
    let store = QdrantStore::new(&resolved.qdrant(), collection, resolved.qdrant_api_key()?)?;
    // Dry runs never contact an embedding endpoint, so they do not need their keys.
    let mut embedders = std::collections::BTreeMap::new();
    if !dry_run {
        for index in &indexes {
            for vector in profiles.vectors_of(index) {
                if let VectorKind::Dense {
                    embedding,
                } = &vector.kind
                    && !embedders.contains_key(embedding)
                {
                    let config = profiles.embeddings.get(embedding).context("undefined embedding endpoint")?;
                    let client = EmbeddingClient::new(config, resolved.embedding_api_key(embedding)?)?;
                    embedders.insert(embedding.clone(), client);
                }
            }
        }
    }
    let cache = EmbeddingCache::new(&resolved.storage().cache_dir);
    // A dry run's plan is its output, so it goes to stdout, with only the planning spinner live.
    let reporter = if dry_run {
        Reporter::stdout()
    } else {
        Reporter::stderr(Work::new(concurrency))
    };
    reporter.step(Step::ConnectingZotero);
    let service = extract_service(&resolved, !dry_run).await?;
    let mineru = resolved.mineru();
    let enrichment = resolved.enrichment();
    // Dry runs send no chat requests, so they do not need the enrichment key either.
    let enricher = match (&enrichment, dry_run) {
        (Some(config), false) => {
            Some(Enricher::new(config, &resolved.enrichment_api_keys()?, &resolved.storage().cache_dir)?)
        }
        _ => None,
    };
    let settings = sync::Settings {
        library: resolved.library_identity(),
        mineru: &mineru,
        enrichment: enrichment.as_ref(),
        profiles,
        indexes: &indexes,
    };
    let mode = if dry_run {
        sync::Mode::DryRun {
            force,
            rebuild,
        }
    } else {
        sync::Mode::Write {
            embedders: &embedders,
            cache: &cache,
            enricher: enricher.as_ref(),
            force,
            rebuild,
        }
    };
    let started = std::time::Instant::now();
    let summary = sync::run(&service, &store, &settings, selectors, mode, &reporter).await;
    reporter.finish();
    let summary = summary?;
    if dry_run {
        println!("{}", summary.line(true));
        return Ok(exit_code(summary.is_failure()));
    }
    record_usage(
        resolved.usage_log(),
        &summary.spent,
        if rebuild {
            "rebuild"
        } else {
            "sync"
        },
    )
    .await;
    let rows = spend::indexing_rows(&summary.spent, &resolved.price_book());
    if reporter.is_live() {
        eprintln!("{}", summary_table(&summary.rows(), started.elapsed()));
        if rows.is_empty() {
            eprintln!("spent: nothing (no requests)");
        } else {
            eprintln!("{}", spend::table("spent", &rows));
        }
    } else if !output::quiet() {
        eprintln!("{}", summary.line(false));
        if rows.is_empty() {
            eprintln!("index: spent nothing (no requests)");
        } else {
            eprint!("{}", spend::lines("index: spent ", &rows));
        }
    }
    Ok(exit_code(summary.is_failure()))
}

/// `usage`: sum the usage log by the indexing and retrieval hierarchies and by endpoint.
async fn run_usage(source: ConfigSource, args: UsageArgs) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    let since = args.since.as_deref().map(parse_since).transpose()?;
    let log = UsageLog::new(&resolved.storage().cache_dir);
    let (lines, malformed) = {
        let log = log.clone();
        tokio::task::spawn_blocking(move || log.read()).await.context("reading the usage log failed")??
    };
    let lines: Vec<_> = lines
        .into_iter()
        .filter(|line| {
            since.is_none_or(|since| {
                chrono::DateTime::parse_from_rfc3339(&line.at).is_ok_and(|at| at.with_timezone(&chrono::Utc) >= since)
            })
        })
        .collect();
    let (indexing, searching) = spend::sum_lines(&lines);
    let prices = resolved.price_book();
    let mut all = indexing.clone();
    all.merge(&searching);
    let summary = spend::UsageSummary {
        log: log.path().display().to_string(),
        since: since.map(|since| since.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        lines: lines.len(),
        malformed,
        indexing: indexing.report(&prices),
        searching: searching.report(&prices),
        endpoints: spend::by_endpoint(&all).report(&prices),
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print!("{}", summary.text(&indexing, &searching, &prices));
    }
    Ok(std::process::ExitCode::SUCCESS)
}

/// `--since`: a date (midnight UTC) or an RFC 3339 time.
fn parse_since(value: &str) -> anyhow::Result<chrono::DateTime<chrono::Utc>> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d") {
        return Ok(date.and_time(chrono::NaiveTime::MIN).and_utc());
    }
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .map(|time| time.with_timezone(&chrono::Utc))
        .map_err(|_| anyhow::anyhow!("--since takes a date (YYYY-MM-DD) or an RFC 3339 time"))
}

fn exit_code(failed: bool) -> std::process::ExitCode {
    if failed {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}

/// The Zotero driver for the configured library (local reads, web fallback and writes).
async fn zotero_driver(resolved: &ResolvedConfig) -> anyhow::Result<ZoteroDriver> {
    use secrecy::ExposeSecret;
    let secret = resolved.zotero_api_key()?.map(|secret| secret.expose_secret().to_owned());
    Ok(ZoteroDriver::new(&resolved.zotero_capability_value(secret), TransportEnablement::all()).await?)
}

pub(super) async fn extract_service(
    resolved: &ResolvedConfig,
    with_mineru_key: bool,
) -> anyhow::Result<ExtractService<ZoteroDriver>> {
    let source = zotero_driver(resolved).await?;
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

/// What the `item` commands share: the driver, the translator, the schema and the spinner.
struct ItemContext {
    zotero: ZoteroDriver,
    translator: TranslatorClient,
    catalog: crate::zotero::item_schema::ItemTypeCatalog,
    /// The planning spinner on a terminal; none with `--json`.
    reporter: Option<Reporter>,
}

impl ItemContext {
    async fn new(source: ConfigSource, json: bool, write_backend: &WriteBackendArg) -> anyhow::Result<Self> {
        let resolved = load_config(source)?;
        let work = Work::new(Concurrency {
            targets: resolved.translator().concurrency,
            ..Concurrency::default()
        });
        let reporter = (!json).then(|| Reporter::stdout_with(work.targets("lookup", "identifiers")));
        if let Some(reporter) = &reporter {
            reporter.step(Step::ConnectingZotero);
        }
        let zotero = zotero_driver(&resolved)
            .await?
            .with_local_writes(LocalKeyStore::new(&resolved.storage().cache_dir))
            .with_write_backend(write_backend.resolve(&resolved));
        let translator = TranslatorClient::new(&resolved.translator())?
            .with_cache(TranslationCache::new(&resolved.storage().cache_dir));
        if let Some(reporter) = &reporter {
            reporter.message(&Phase::ReadingSchema.to_string());
        }
        let catalog = operation::item_types(&zotero).await?;
        Ok(Self {
            zotero,
            translator,
            catalog,
            reporter,
        })
    }

    /// Shows a phase: the lookups of identifiers as a live list, the other phases on the
    /// spinner.
    fn progress(&self, phase: Phase) {
        let Some(reporter) = &self.reporter else {
            return;
        };
        match phase {
            Phase::LookingUp {
                done: 0,
                total,
            } if total > 0 => reporter.planned(&(0..total).map(TargetWeight::plain).collect::<Vec<_>>()),
            Phase::LookingUp {
                ..
            } => {}
            Phase::Looking {
                slot,
                identifier,
            } => reporter.started(slot, identifier),
            Phase::Looked {
                slot,
                found,
            } => reporter.finished(slot, found, None),
            phase => reporter.message(&phase.to_string()),
        }
    }

    fn finish(&self) {
        if let Some(reporter) = &self.reporter {
            reporter.finish();
        }
    }
}

/// The `--json` form of an `item` command's report.
#[derive(serde::Serialize)]
struct ItemJson<'a, T> {
    summary: &'a str,
    /// `local-api` or `web-api` for the reads; the API written to once anything was written.
    source: &'a str,
    library_version: Option<i64>,
    warnings: &'a [String],
    results: &'a [T],
}

/// Prints a report as one line per result and a summary line, or as JSON.
fn print_item_report<T: serde::Serialize>(
    report: &Report<T>,
    summary: &str,
    json: bool,
    line: impl Fn(&T) -> String,
) -> anyhow::Result<()> {
    if json {
        let output = ItemJson {
            summary,
            source: report.source,
            library_version: report.version,
            warnings: &report.warnings,
            results: &report.results,
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    for result in &report.results {
        print!("{}", line(result));
    }
    for warning in &report.warnings {
        println!("{}", output::log(Level::Warning, &safe_text(warning), Stream::Stdout));
    }
    println!("{summary}");
    Ok(())
}

/// `status=count` pairs in first-seen order.
fn count_line<'a>(statuses: impl Iterator<Item = &'a str>) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for status in statuses {
        match counts.iter_mut().find(|(name, _)| *name == status) {
            Some((_, count)) => *count += 1,
            None => counts.push((status, 1)),
        }
    }
    counts.iter().map(|(name, count)| format!("{name}={count}")).collect::<Vec<_>>().join(" ")
}

fn quoted_title(item: Option<&serde_json::Value>) -> Option<String> {
    item.and_then(|item| item.get("title"))
        .and_then(serde_json::Value::as_str)
        .map(|title| format!("\"{}\"", safe_text(title)))
}

const fn lookup_status(status: LookupStatus) -> (Change, &'static str) {
    match status {
        LookupStatus::Found => (Change::Add, "found"),
        LookupStatus::Added => (Change::Add, "added"),
        LookupStatus::Duplicate => (Change::Same, "duplicate"),
        LookupStatus::NotFound => (Change::Fail, "not_found"),
        LookupStatus::Invalid => (Change::Fail, "invalid"),
        LookupStatus::Failed => (Change::Fail, "failed"),
    }
}

/// An item command's rows on stdout: the result row, then indented detail rows and warnings.
fn item_rows(head: &Row, details: &[Row], warnings: &[String]) -> String {
    use std::fmt::Write;
    let mut out = format!("{}\n", output::row(head, Stream::Stdout, 0));
    for detail in details {
        let _ = writeln!(out, "  {}", output::row(detail, Stream::Stdout, 2));
    }
    for warning in warnings {
        let _ = writeln!(out, "  {}", output::log(Level::Warning, &safe_text(warning), Stream::Stdout));
    }
    out
}

fn lookup_line(result: &LookupResult) -> String {
    use std::fmt::Write;
    let (change, status) = lookup_status(result.status);
    let mut head = format!("{status} {}", safe_text(result.normalized.as_deref().unwrap_or(&result.identifier)));
    if let Some(key) = &result.key {
        let _ = write!(head, " key={key}");
    }
    let mut tail = String::new();
    if let Some(item_type) = result.item.as_ref().and_then(|item| item.get("itemType")).and_then(|t| t.as_str()) {
        let _ = write!(tail, "({item_type})");
    }
    if let Some(message) = &result.message {
        let _ = write!(tail, ": {}", safe_text(message));
    }
    let row = Row {
        change,
        head,
        title: quoted_title(result.item.as_ref()),
        tail,
    };
    item_rows(&row, &pdf_row(result.pdf.as_ref()).into_iter().collect::<Vec<_>>(), &result.warnings)
}

/// `pdf would_attach published https://...`, or nothing without a PDF result.
fn pdf_row(pdf: Option<&PdfReport>) -> Option<Row> {
    use std::fmt::Write;
    let pdf = pdf?;
    let mut tail = String::new();
    if let Some(version) = pdf.version {
        let _ = write!(
            tail,
            " {}",
            serde_json::to_value(version).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
        );
    }
    if let Some(key) = &pdf.key {
        let _ = write!(tail, " key={key}");
    }
    if let Some(url) = &pdf.url {
        let _ = write!(tail, " {}", safe_text(url));
    }
    if let Some(message) = &pdf.message {
        let _ = write!(tail, ": {}", safe_text(message));
    }
    let (change, status) = pdf_status(pdf.status);
    Some(Row {
        change,
        head: format!("pdf {status}"),
        title: None,
        tail: tail.trim_start().to_owned(),
    })
}

const fn pdf_status(status: PdfStatus) -> (Change, &'static str) {
    match status {
        PdfStatus::Present => (Change::Same, "present"),
        PdfStatus::WouldAttach => (Change::Add, "would_attach"),
        PdfStatus::Attached => (Change::Add, "attached"),
        PdfStatus::NoneFound => (Change::Same, "none_found"),
        PdfStatus::Failed => (Change::Fail, "failed"),
    }
}

/// ` pdf: would_attach=1 none_found=2`, or nothing without PDF results.
fn pdf_counts<'a>(pdfs: impl Iterator<Item = &'a PdfReport>) -> String {
    let counts = count_line(pdfs.map(|pdf| pdf_status(pdf.status).1));
    if counts.is_empty() {
        String::new()
    } else {
        format!(" pdf: {counts}")
    }
}

const fn enrich_status(status: EnrichStatus) -> (Change, &'static str) {
    match status {
        EnrichStatus::Filled => (Change::Add, "filled"),
        EnrichStatus::WouldFill => (Change::Add, "would_fill"),
        EnrichStatus::Unchanged => (Change::Same, "unchanged"),
        EnrichStatus::Skipped => (Change::Same, "skipped"),
        EnrichStatus::NotInLibrary => (Change::Fail, "not_in_library"),
        EnrichStatus::Conflict => (Change::Fail, "conflict"),
        EnrichStatus::Failed => (Change::Fail, "failed"),
    }
}

/// Field values are shown up to this many characters in conflict lines.
const VALUE_CHARS: usize = 60;

fn short_value(value: &serde_json::Value) -> String {
    let text = match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => format!("{} entries", items.len()),
        other => other.to_string(),
    };
    let text = safe_text(&text);
    match text.char_indices().nth(VALUE_CHARS) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

/// The result row of an enriched item, then a `+` row per filled field, a `~` row per kept
/// conflict, its PDF row and its warnings.
fn enrich_line(result: &EnrichResult) -> String {
    use std::fmt::Write;
    let (change, status) = enrich_status(result.status);
    let mut head = status.to_owned();
    if let Some(key) = &result.key {
        let _ = write!(head, " {key}");
    } else if let Some(selector) = &result.selector {
        let _ = write!(head, " {}", safe_text(selector));
    }
    let mut tail = String::new();
    if let Some(identifier) = &result.identifier {
        let _ = write!(tail, " {}", safe_text(identifier));
    }
    if let Some(version) = result.version {
        let _ = write!(tail, " version={version}");
    }
    if let Some(message) = &result.message {
        let _ = write!(tail, ": {}", safe_text(message));
    }
    let row = Row {
        change,
        head,
        title: result.title.as_deref().map(|title| format!("\"{}\"", safe_text(title))),
        tail: tail.trim_start().to_owned(),
    };
    // The values take the title's place: a terminal shortens them to fit.
    let fills = result.filled.iter().map(|(field, value)| Row {
        change: Change::Add,
        head: format!("{field}:"),
        title: Some(format!("\"{}\"", short_value(value))),
        tail: String::new(),
    });
    let conflicts = result.conflicts.iter().map(|conflict| Row {
        change: Change::Modify,
        head: format!("{}:", conflict.field),
        title: Some(format!(
            "keeps \"{}\", translation has \"{}\"",
            short_value(&conflict.current),
            short_value(&conflict.translated)
        )),
        tail: String::new(),
    });
    let details: Vec<Row> = fills.chain(conflicts).chain(pdf_row(result.pdf.as_ref())).collect();
    item_rows(&row, &details, &result.warnings)
}

/// `item add`: look up identifiers; with `--apply`, create those the library lacks.
async fn run_item_add(source: ConfigSource, args: ItemAddArgs) -> anyhow::Result<std::process::ExitCode> {
    let context = ItemContext::new(source, args.json, &args.write_backend).await?;
    let request = LookupRequest {
        identifiers: args.identifiers,
        add: args.apply,
        allow_duplicate: args.allow_duplicate,
        collections: lines(&args.collections),
        tags: args.tags,
        refresh: args.refresh,
    };
    let report = operation::lookup(&context.zotero, &context.translator, &context.catalog, &request, &|phase| {
        context.progress(phase)
    })
    .await;
    context.finish();
    let report = report?;
    let counts = count_line(report.results.iter().map(|result| lookup_status(result.status).1));
    let pdfs = pdf_counts(report.results.iter().filter_map(|result| result.pdf.as_ref()));
    let preview = if request.add {
        ""
    } else {
        " (preview: nothing written; --apply creates the found items and attaches their PDFs)"
    };
    let summary = format!("item add: {counts} total={}{pdfs}{preview}", report.results.len());
    print_item_report(&report, &summary, args.json, lookup_line)?;
    Ok(exit_code(report.results.iter().any(LookupResult::is_failure)))
}

/// `item enrich`: plan the fills of the selected items; with `--apply`, write them.
async fn run_item_list(source: ConfigSource, args: ItemListArgs) -> anyhow::Result<std::process::ExitCode> {
    use std::io::{IsTerminal as _, Write as _};

    use crate::zotero::listing::{self, ListRequest};

    let selectors = args.scope.union();
    let resolved = load_config(source)?;
    // The spinner goes to stderr on a terminal only; stdout stays the listing.
    let reporter = (!args.json).then(Reporter::stdout);
    if let Some(reporter) = &reporter {
        reporter.step(Step::ConnectingZotero);
    }
    let zotero = zotero_driver(&resolved).await?;
    let request = ListRequest {
        items: &selectors.items,
        collections: &selectors.collections,
        all: selectors.all,
    };
    let items = listing::list(&zotero, &request, |step| {
        if let Some(reporter) = &reporter {
            reporter.message(step);
        }
    })
    .await;
    if let Some(reporter) = &reporter {
        reporter.finish();
    }
    let items = items?;
    let mut stdout = std::io::stdout().lock();
    if args.json {
        serde_json::to_writer_pretty(&mut stdout, &items)?;
        writeln!(stdout)?;
    } else if stdout.is_terminal() {
        let width = console::Term::stdout().size_checked().map_or(80, |(_, columns)| usize::from(columns));
        for line in listing::table(&items, width) {
            writeln!(stdout, "{line}")?;
        }
    } else {
        for item in &items {
            writeln!(stdout, "{}", listing::line(item))?;
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

async fn run_item_enrich(source: ConfigSource, args: ItemEnrichArgs) -> anyhow::Result<std::process::ExitCode> {
    let selectors = args.scope.union();
    if args.identifiers.is_empty() {
        selectors
            .require_selection()
            .map_err(|_| anyhow::anyhow!("select items with IDENTIFIER arguments, --item, --collection or --all"))?;
    }
    let mut targets = Vec::new();
    for item in &selectors.items {
        let selector = ItemSelector::parse(item);
        if selector.is_empty() {
            anyhow::bail!("item selector must not be empty");
        }
        targets.push(EnrichTarget {
            item: Some(selector),
            identifier: None,
            label: item.clone(),
        });
    }
    targets.extend(args.identifiers.iter().map(|identifier| EnrichTarget {
        item: None,
        identifier: Some(identifier.clone()),
        label: identifier.clone(),
    }));
    let request = EnrichRequest {
        targets,
        collections: selectors.collections,
        all: selectors.all,
        apply: args.apply,
        refresh: args.refresh,
    };
    let context = ItemContext::new(source, args.json, &args.write_backend).await?;
    let report = operation::enrich(&context.zotero, &context.translator, &context.catalog, &request, &|phase| {
        context.progress(phase)
    })
    .await;
    context.finish();
    let report = report?;
    let counts = count_line(report.results.iter().map(|result| enrich_status(result.status).1));
    let pdfs = pdf_counts(report.results.iter().filter_map(|result| result.pdf.as_ref()));
    let preview = if request.apply {
        ""
    } else {
        " (preview: nothing written; --apply fills the fields and attaches the PDFs)"
    };
    let summary = format!("item enrich: {counts} total={}{pdfs}{preview}", report.results.len());
    print_item_report(&report, &summary, args.json, enrich_line)?;
    Ok(exit_code(report.results.iter().any(EnrichResult::is_failure)))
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
            let failed = Row {
                change: Change::Fail,
                head: format!("lookup_failed selector={}", safe_text(selector)),
                title: None,
                tail: String::new(),
            };
            let _ = writeln!(output, "{}", output::row(&failed, Stream::Stdout, 0));
            continue;
        }
        let (change, status) = match row.status {
            TargetStatus::Cached => (Change::Same, "cached".to_owned()),
            TargetStatus::NeedsExtraction(source) => (Change::Add, format!("needs_extraction source={source}")),
            TargetStatus::Skipped => (Change::Same, "skipped".to_owned()),
            TargetStatus::Unavailable(reason) => (Change::Fail, format!("unavailable reason={reason}")),
        };
        let planned = Row {
            change,
            head: status,
            title: None,
            tail: format!(
                "parent={} ({}) attachment={} ({}) filename={} size={}",
                row.parent_key,
                safe_text(row.parent_title.as_deref().unwrap_or("(untitled)")),
                row.attachment_key,
                safe_text(row.attachment_title.as_deref().unwrap_or("(untitled)")),
                row.filename.as_deref().map(safe_filename).unwrap_or_else(|| "unknown".into()),
                row.byte_length.map(crate::format::bytes).unwrap_or_else(|| "unknown".into()),
            ),
        };
        let _ = writeln!(output, "{}", output::row(&planned, Stream::Stdout, 0));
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

    fn parse(args: &[&str]) -> Command {
        use clap::Parser as _;
        Cli::try_parse_from(std::iter::once("laboro").chain(args.iter().copied())).expect("parses").command
    }

    /// `--item` and `--collection` take several values per flag and stay repeatable.
    #[test]
    fn selector_flags_take_lists() {
        let Command::Index(IndexCommand::Sync(args)) =
            parse(&["index", "sync", "--item", "A", "B", "--collection", "X", "Y", "--item", "C"])
        else {
            panic!("index sync");
        };
        assert_eq!(args.selectors.scope.item, ["A", "B", "C"]);
        assert_eq!(args.selectors.scope.collection, ["X", "Y"]);

        // One argument holding a newline-separated list, as from a quoted `"$(jq -r …)"`.
        let Command::Item(ItemCommand::List(args)) = parse(&["item", "list", "--item", "K1\nK2\n", "K2"]) else {
            panic!("item list");
        };
        assert_eq!(args.scope.union().items, ["K1", "K2"]);

        let Command::Item(ItemCommand::List(args)) = parse(&["item", "list", "--item", "K1", "K2", "--json"]) else {
            panic!("item list");
        };
        assert_eq!(args.scope.item, ["K1", "K2"]);
        assert!(args.json);

        // Identifiers go before `--item` or after `--`.
        let Command::Item(ItemCommand::Enrich(args)) =
            parse(&["item", "enrich", "10.1/x", "--item", "K1", "K2", "--", "10.1/y"])
        else {
            panic!("item enrich");
        };
        assert_eq!(args.scope.item, ["K1", "K2"]);
        assert_eq!(args.identifiers, ["10.1/x", "10.1/y"]);

        let Command::Item(ItemCommand::Add(args)) =
            parse(&["item", "add", "10.1/x", "--collection", "C1", "C2", "--tag", "a", "b"])
        else {
            panic!("item add");
        };
        assert_eq!(args.collections, ["C1", "C2"]);
        assert_eq!(args.tags, ["a", "b"]);
    }

    /// `--write-backend` on the writing commands and `mcp`; `zotero authorize [--forget]`.
    #[test]
    fn write_backend_flags_and_authorize_parse() {
        let Command::Item(ItemCommand::Enrich(args)) =
            parse(&["item", "enrich", "--all", "--apply", "--write-backend", "web"])
        else {
            panic!("item enrich");
        };
        assert_eq!(args.write_backend.write_backend, Some(WriteBackend::Web));
        let Command::Item(ItemCommand::Add(args)) = parse(&["item", "add", "10.1/x", "--write-backend", "local"])
        else {
            panic!("item add");
        };
        assert_eq!(args.write_backend.write_backend, Some(WriteBackend::Local));
        let Command::Mcp(args) = parse(&["mcp", "--write-backend", "auto"]) else {
            panic!("mcp");
        };
        assert_eq!(args.write_backend.write_backend, Some(WriteBackend::Auto));
        let Command::Mcp(args) = parse(&["mcp"]) else {
            panic!("mcp");
        };
        assert_eq!(args.write_backend.write_backend, None, "without the flag the configuration decides");
        use clap::Parser as _;
        assert!(Cli::try_parse_from(["laboro", "mcp", "--write-backend", "remote"]).is_err());
        let Command::Zotero(ZoteroCommand::Authorize(args)) = parse(&["zotero", "authorize", "--forget"]) else {
            panic!("zotero authorize");
        };
        assert!(args.forget);
    }

    /// `mcp --transport` and `--bind`; the bind address must be a socket address.
    #[test]
    fn mcp_transport_flags_parse() {
        let Command::Mcp(args) = parse(&["mcp", "--transport", "http", "--bind", "[::1]:9000"]) else {
            panic!("mcp");
        };
        assert_eq!(args.transport, Some(McpTransport::Http));
        assert_eq!(args.bind, Some("[::1]:9000".parse().expect("address")));
        use clap::Parser as _;
        assert!(Cli::try_parse_from(["laboro", "mcp", "--bind", "localhost:9000"]).is_err());
        assert!(Cli::try_parse_from(["laboro", "mcp", "--transport", "sse"]).is_err());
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
