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
use super::output::{self, Concurrency, ConfigSummary, Look, Reporter, Stream, Work, summary_table};
use super::review;
use super::status;
use super::usage as spend;
use crate::config::{ConfigSource, McpTransport, ResolvedConfig};
use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::embedding_cache::EmbeddingCache;
use crate::semantic::enrich::Enricher;
use crate::semantic::eval;
use crate::semantic::extract::{ExtractPlan, ExtractService, OutcomeKind, SelectorUnion, TargetStatus};
use crate::semantic::filter::CheckedFilter;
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
use console::Style;

/// The help heading of the options every command takes.
const GLOBAL: &str = "Global Options";

/// Top-level CLI for the Zotero MCP server and indexing pipeline.
#[derive(Parser)]
#[command(name = "laboro", version, propagate_version = true)]
#[command(about = "Zotero research workflows over MCP, with a semantic index of your library's PDFs")]
pub(crate) struct Cli {
    /// Configuration file (default: see `laboro config path`).
    #[arg(long = "config", value_name = "PATH", global = true, help_heading = GLOBAL)]
    pub(crate) config: Option<std::path::PathBuf>,
    /// More logs on stderr: -v warnings, -vv info, -vvv debug, -vvvv trace.
    #[arg(short, long, action = clap::ArgAction::Count, global = true, help_heading = GLOBAL)]
    pub(crate) verbose: u8,
    /// Only problems and results: no header, progress or summary.
    #[arg(short, long, global = true, conflicts_with = "verbose", help_heading = GLOBAL)]
    pub(crate) quiet: bool,
    /// When to use colours.
    #[arg(long, value_enum, value_name = "WHEN", default_value_t = output::ColorChoice::Auto, global = true, help_heading = GLOBAL)]
    pub(crate) color: output::ColorChoice,
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Available top-level subcommands.
#[derive(Subcommand)]
pub(crate) enum Command {
    /// Serve MCP over stdio or loopback HTTP.
    Mcp(McpArgs),
    /// Manage the semantic index.
    #[command(subcommand)]
    Index(IndexCommand),
    /// Add library items and fill their metadata.
    #[command(subcommand)]
    Item(ItemCommand),
    /// Create and locate the configuration file.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Manage access to the running Zotero.
    #[command(subcommand)]
    Zotero(ZoteroCommand),
    /// Sum the usage log: requests, tokens and costs.
    Usage(UsageArgs),
}

/// Arguments of `mcp`.
#[derive(clap::Args, Debug)]
pub(crate) struct McpArgs {
    /// Transport; overrides `[mcp].transport`.
    #[arg(long, value_enum, value_name = "TRANSPORT")]
    pub(crate) transport: Option<McpTransport>,
    /// Loopback address for HTTP, e.g. `127.0.0.1:23120`; overrides `[mcp].bind`.
    #[arg(long, value_name = "ADDR")]
    pub(crate) bind: Option<std::net::SocketAddr>,
    /// Limit the server to this collection (key or unique name) and its subcollections;
    /// repeatable. Default: `LABORO_MCP_SCOPE` (comma-separated).
    #[arg(long, value_name = "COLLECTION")]
    pub(crate) scope: Vec<String>,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// The variable naming the collections `laboro mcp` is limited to, comma-separated.
const SCOPE_ENV: &str = "LABORO_MCP_SCOPE";

/// The collections of `--scope`, else of [`SCOPE_ENV`]'s value `env`.
fn mcp_scope(flags: Vec<String>, env: Option<String>) -> Vec<String> {
    if !flags.is_empty() {
        return flags;
    }
    env.iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The `--write-backend` flag of the writing commands. Only the user chooses where writes go; no
/// MCP tool takes a backend.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct WriteBackendArg {
    /// Where writes go; overrides `[zotero].write_backend`.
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
    /// Ask Zotero for a local API key for writes and store it.
    Authorize(AuthorizeArgs),
}

/// Arguments of `zotero authorize`.
#[derive(clap::Args, Debug)]
pub(crate) struct AuthorizeArgs {
    /// Delete the stored key instead.
    #[arg(long)]
    pub(crate) forget: bool,
}

/// Arguments of `usage`.
#[derive(clap::Args, Debug)]
pub(crate) struct UsageArgs {
    /// Only entries from this date (YYYY-MM-DD, UTC) or RFC 3339 time on.
    #[arg(long, value_name = "DATE", value_parser = parse_since)]
    pub(crate) since: Option<chrono::DateTime<chrono::Utc>>,
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Subcommands for the `item` command. `add` and `enrich` preview by default; `--apply` writes
/// through the selected write backend (`--write-backend`, `[zotero].write_backend`).
#[derive(Subcommand)]
pub(crate) enum ItemCommand {
    /// Add items by DOI, ISBN, PMID or arXiv ID.
    Add(ItemAddArgs),
    /// Fill empty fields of items from their identifiers.
    Enrich(ItemEnrichArgs),
    /// List items: all, or the selected ones.
    List(ItemListArgs),
}

/// Arguments of `item list`.
#[derive(clap::Args, Debug)]
pub(crate) struct ItemListArgs {
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// Print JSON: the items' Zotero `data` objects.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `item add`.
#[derive(clap::Args, Debug)]
pub(crate) struct ItemAddArgs {
    /// DOIs, ISBNs, PMIDs or arXiv IDs: bare, prefixed or as URLs.
    #[arg(value_name = "IDENTIFIER", required = true)]
    pub(crate) identifiers: Vec<String>,
    /// Write the items and attach open-access PDFs; else only preview.
    #[arg(long)]
    pub(crate) apply: bool,
    /// Also add identifiers the library already holds.
    #[arg(long)]
    pub(crate) allow_duplicate: bool,
    /// Add the items to these collections (keys).
    #[arg(long = "collection", value_name = "KEY", num_args = 1..)]
    pub(crate) collections: Vec<String>,
    /// Tag the added items.
    #[arg(long = "tag", value_name = "TAG", num_args = 1..)]
    pub(crate) tags: Vec<String>,
    /// Ignore cached translation server answers.
    #[arg(long)]
    pub(crate) refresh: bool,
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// Arguments of `item enrich`: identifiers and the index selectors, at least one of them.
#[derive(clap::Args, Debug)]
#[command(group(
    clap::ArgGroup::new("targets").args(["identifiers", "collection", "item", "all"]).required(true).multiple(true)
))]
pub(crate) struct ItemEnrichArgs {
    /// Items by DOI, ISBN, PMID or arXiv ID.
    #[arg(value_name = "IDENTIFIER")]
    pub(crate) identifiers: Vec<String>,
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// Write the fields and attach open-access PDFs; else only preview.
    #[arg(long)]
    pub(crate) apply: bool,
    /// Review each item before writing it (needs a terminal).
    #[arg(short, long, requires = "apply", conflicts_with = "json")]
    pub(crate) interactive: bool,
    /// Ignore cached translation server answers.
    #[arg(long)]
    pub(crate) refresh: bool,
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
    #[command(flatten)]
    pub(crate) write_backend: WriteBackendArg,
}

/// Subcommands for the `config` command.
#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    /// Print a commented default configuration.
    Init,
    /// Print the configuration file and the cache directory.
    Path(ConfigPathArgs),
    /// Load the configuration without contacting services.
    Check,
}

/// Arguments of `config path`.
#[derive(clap::Args, Debug)]
pub(crate) struct ConfigPathArgs {
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Subcommands for the `index` command.
///
/// `--collection` and `--item` are repeatable (set union) and `--all` is
/// optional; at least one selector is required.
#[derive(Subcommand)]
pub(crate) enum IndexCommand {
    /// Extract PDFs through MinerU into the cache.
    Extract(IndexSelectors),
    /// Index the selection and remove what is in the trash; with `--all`, also what left the library.
    Sync(UpdateArgs),
    /// Re-index the selection, recreating collections whose layout changed.
    Rebuild(SyncArgs),
    /// Measure retrieval quality on a query file.
    Eval(EvalArgs),
    /// Search with a retrieval profile.
    Search(SearchArgs),
    /// Report configuration, services, coverage and caches.
    Status(StatusArgs),
    /// Carry cached enrichment answers to the 0.21 chunking (one-time; no model calls).
    Migrate(IndexSelectors),
}

/// The repeatable `--index` flag.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct IndexNames {
    /// Only these indexes (default: all).
    #[arg(long = "index", value_name = "NAME")]
    pub(crate) index: Vec<String>,
}

/// Arguments of `index search`.
#[derive(clap::Args, Debug)]
pub(crate) struct SearchArgs {
    /// Query text.
    pub(crate) query: String,
    /// Retrieval profile (default: `[retrieval].default`).
    #[arg(long, value_name = "NAME")]
    pub(crate) profile: Option<String>,
    /// Hits to return.
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) limit: u64,
    /// Filter object as `zotero_semantic_search` takes it.
    #[arg(long, value_name = "JSON", value_parser = parse_filter)]
    pub(crate) filter: Option<CheckedFilter>,
    /// Print JSON.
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
    /// Write the state tags to Zotero (needs `[tags].states`).
    #[arg(long)]
    pub(crate) tag: bool,
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// Arguments of `index eval`.
#[derive(clap::Args, Debug)]
pub(crate) struct EvalArgs {
    /// TOML file of `[[query]]` tables.
    #[arg(long, value_name = "FILE")]
    pub(crate) queries: std::path::PathBuf,
    /// Which queries to run.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) split: eval::Splits,
    /// Hits per query, also the deepest rank counted.
    #[arg(long, default_value_t = eval::DEFAULT_LIMIT, value_parser = clap::value_parser!(u64).range(1..=1000))]
    pub(crate) limit: u64,
    /// Profiles to measure (default: `[retrieval].default`).
    #[arg(long, value_name = "NAME", conflicts_with = "all_profiles")]
    pub(crate) profile: Vec<String>,
    /// Measure every profile.
    #[arg(long)]
    pub(crate) all_profiles: bool,
    /// Print JSON.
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
    /// Allow large deletions and recreating a collection.
    #[arg(long)]
    pub(crate) force: bool,
}

/// Arguments of `index sync`.
#[derive(clap::Args, Debug)]
pub(crate) struct UpdateArgs {
    #[command(flatten)]
    pub(crate) sync: SyncArgs,
    /// Also re-index outdated attachments that need model requests.
    #[arg(long)]
    pub(crate) update: bool,
}

/// Repeatable selector flags shared by the index subcommands, at least one of them, plus
/// `--dry-run` and `--json`.
#[derive(clap::Args, Debug)]
#[command(group(clap::ArgGroup::new("selection").args(["collection", "item", "all"]).required(true).multiple(true)))]
pub(crate) struct IndexSelectors {
    #[command(flatten)]
    pub(crate) scope: IndexScope,
    /// Show the plan; write nothing.
    #[arg(long = "dry-run")]
    pub(crate) dry_run: bool,
    /// Print JSON.
    #[arg(long)]
    pub(crate) json: bool,
}

/// The repeatable selector flags.
#[derive(clap::Args, Debug)]
pub(crate) struct IndexScope {
    /// Collections, with subcollections, by name or key.
    #[arg(long = "collection", value_name = "NAME_OR_KEY", num_args = 1..)]
    pub(crate) collection: Vec<String>,
    /// Items by key, citation key or exact title.
    #[arg(long = "item", value_name = "TITLE_OR_KEY", num_args = 1..)]
    pub(crate) item: Vec<String>,
    /// The whole library.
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
        Command::Index(IndexCommand::Sync(args)) => run_index_sync(source, args.sync, false, args.update).await,
        Command::Index(IndexCommand::Rebuild(args)) => run_index_sync(source, args, true, true).await,
        Command::Index(IndexCommand::Eval(args)) => run_index_eval(source, args).await,
        Command::Index(IndexCommand::Search(args)) => run_index_search(source, args).await,
        Command::Index(IndexCommand::Status(args)) => run_index_status(source, args).await,
        Command::Index(IndexCommand::Migrate(selectors)) => run_index_migrate(source, selectors).await,
        Command::Item(ItemCommand::Add(args)) => run_item_add(source, args).await,
        Command::Item(ItemCommand::Enrich(args)) => run_item_enrich(source, args).await,
        Command::Item(ItemCommand::List(args)) => run_item_list(source, args).await,
        Command::Config(ConfigCommand::Init) => {
            print!("{}", crate::config::SAMPLE_TOML);
            Ok(std::process::ExitCode::SUCCESS)
        }
        Command::Config(ConfigCommand::Path(args)) => run_config_path(source, args),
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

/// What `config path --json` prints.
#[derive(serde::Serialize)]
struct ConfigPaths {
    /// The file that would be loaded; none when the built-in defaults apply.
    config_file: Option<std::path::PathBuf>,
    /// Whether that file exists (`--config` may name a missing one).
    exists: bool,
    /// Where discovery looked, when it found no file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<std::path::PathBuf>,
    /// None when the configuration does not load.
    cache_dir: Option<std::path::PathBuf>,
}

/// `config path`: the configuration file discovery selects (or the candidates) and the cache directory.
fn run_config_path(source: ConfigSource, args: ConfigPathArgs) -> anyhow::Result<std::process::ExitCode> {
    let (config_file, exists, candidates, from_env) = match &source {
        ConfigSource::Explicit(path) => (Some(path.clone()), path.is_file(), Vec::new(), false),
        ConfigSource::Default => match crate::config::discovered_config_path() {
            Some(path) => (Some(path), true, Vec::new(), crate::config::config_dir_override().is_some()),
            None => (None, false, crate::config::config_candidates(), false),
        },
    };
    let loaded = load_config(source);
    let cache_dir = loaded.as_ref().ok().map(|resolved| resolved.storage().cache_dir.clone());
    if args.json {
        let paths = ConfigPaths {
            config_file,
            exists,
            candidates,
            cache_dir,
        };
        println!("{}", serde_json::to_string_pretty(&paths)?);
    } else {
        let origin = |env: bool, name: &str| {
            if env {
                format!(" (from {name})")
            } else {
                String::new()
            }
        };
        match &config_file {
            Some(path) if !exists => println!("config file: {} (missing)", path.display()),
            Some(path) => {
                println!("config file: {}{}", path.display(), origin(from_env, crate::config::CONFIG_DIR_ENV))
            }
            None => {
                println!("config file: none, using built-in defaults; looked for:");
                for candidate in &candidates {
                    println!("  {}", candidate.display());
                }
            }
        }
        if let Some(cache_dir) = &cache_dir {
            let from_env = std::env::var_os(crate::config::CACHE_DIR_ENV).is_some_and(|value| !value.is_empty());
            println!("cache dir:   {}{}", cache_dir.display(), origin(from_env, crate::config::CACHE_DIR_ENV));
        }
    }
    loaded.map(|_| std::process::ExitCode::SUCCESS)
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

/// Prints the configuration header of an index command on stderr unless `--json` or `--quiet`; returns the
/// services' concurrency for the live display.
fn print_header(
    title: &str,
    file: Option<&std::path::Path>,
    resolved: &ResolvedConfig,
    profiles: Vec<String>,
    json: bool,
) -> Concurrency {
    let summary = ConfigSummary::new(file, resolved, profiles);
    if !json && !output::quiet() {
        eprint!("{}", summary.header(title));
    }
    summary.concurrency()
}

/// Run the MCP server until the transport closes (stdio) or Ctrl-C (HTTP).
async fn run_mcp(source: ConfigSource, args: McpArgs) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(source)?;
    let transport = resolved.mcp().with_overrides(args.transport, args.bind)?;
    let scope = mcp_scope(args.scope, std::env::var(SCOPE_ENV).ok());
    mcp::serve(resolved, args.write_backend.write_backend, transport, &scope).await?;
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
    let concurrency = print_header("laboro index extract", file.as_deref(), &resolved, Vec::new(), selectors.json);
    let _lock = write_lock(&resolved, selectors.dry_run)?;
    let reporter = Reporter::stderr(Work::new(concurrency));
    reporter.step(Step::ConnectingZotero);
    let service = extract_service(&resolved, !selectors.dry_run).await?;
    let plan = service.plan(&selectors.union(), &reporter).await?;
    if selectors.dry_run {
        reporter.finish();
        if selectors.json {
            println!("{}", serde_json::to_string_pretty(&plan_json(&plan))?);
        } else {
            print!("{}", render_plan(&plan));
        }
        return Ok(exit_code(plan.has_failures()));
    }
    if !selectors.json {
        reporter.suspend(|| print!("{}", render_plan(&plan)));
    }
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
    let rows = [
        ("extracted", extracted),
        ("cached", count(OutcomeKind::Cached)),
        ("skipped", count(OutcomeKind::Skipped)),
        ("failed", failed),
        ("total", outcomes.len()),
    ];
    if selectors.json {
        let summary: serde_json::Map<String, serde_json::Value> =
            rows.iter().map(|(name, count)| ((*name).to_owned(), (*count).into())).collect();
        let output = serde_json::json!({"results": outcomes, "summary": summary});
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(exit_code(failed > 0));
    }
    if reporter.is_live() {
        eprintln!("{}", summary_table(&rows, started.elapsed()));
    }
    println!("index: extracted={extracted} failed={failed} total={}", outcomes.len());
    Ok(exit_code(failed > 0))
}

/// `index migrate`: copies the cached enrichment answers of each selected attachment with a cached
/// MinerU result to its current inputs, once per distinct chunking. No model, embedding or Qdrant
/// calls.
async fn run_index_migrate(source: ConfigSource, selectors: IndexSelectors) -> anyhow::Result<std::process::ExitCode> {
    use crate::semantic::enrich::legacy::{Migrated, migrate};
    let file = config_file(&source);
    let resolved = load_config(source)?;
    print_header("laboro index migrate", file.as_deref(), &resolved, Vec::new(), selectors.json);
    let enrichment = resolved.enrichment().context("no [enrichment.*] is configured; nothing to migrate")?;
    let mut chunkings: Vec<crate::semantic::mineru::chunker::ChunkingConfig> = Vec::new();
    for index in resolved.indexes(&[])? {
        if !chunkings.contains(&index.chunking) {
            chunkings.push(index.chunking);
        }
    }
    let _lock = write_lock(&resolved, selectors.dry_run)?;
    let reporter = Reporter::stderr(Work::default());
    reporter.step(Step::ConnectingZotero);
    let service = extract_service(&resolved, false).await?;
    let plan = service.plan(&selectors.union(), &reporter).await?;
    reporter.finish();
    let cache_dir = resolved.storage().cache_dir.clone();
    let mut total = Migrated::default();
    let mut unextracted = 0;
    for row in &plan.rows {
        let Some(prepared) = row.prepared.as_ref().filter(|_| row.status == TargetStatus::Cached) else {
            unextracted += usize::from(matches!(row.status, TargetStatus::NeedsExtraction(_)));
            continue;
        };
        let structured = service.read_cached(prepared).await?;
        let images = service.read_cached_images(prepared).await?;
        let title = prepared.parent.title().unwrap_or_default().to_owned();
        let (enrichment, chunkings, cache_dir) = (enrichment.clone(), chunkings.clone(), cache_dir.clone());
        let dry_run = selectors.dry_run;
        let migrated = tokio::task::spawn_blocking(move || -> anyhow::Result<Migrated> {
            let parsed = crate::semantic::mineru::document::parse(&structured)?;
            let mut migrated = Migrated::default();
            for chunking in &chunkings {
                migrated.add(migrate(&enrichment, &cache_dir, &title, &parsed, chunking, &images, dry_run)?);
            }
            Ok(migrated)
        })
        .await
        .context("migration task failed")?
        .with_context(|| format!("[{}] migration failed", row.attachment_key))?;
        total.add(migrated);
    }
    let rows = [
        ("copied", total.copied),
        ("present", total.present),
        ("missing", total.missing),
        ("not extracted", unextracted),
    ];
    if selectors.json {
        let summary: serde_json::Map<String, serde_json::Value> =
            rows.iter().map(|(name, count)| ((*name).to_owned(), (*count).into())).collect();
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        let verb = if selectors.dry_run {
            "would copy"
        } else {
            "copied"
        };
        println!(
            "migrate: {verb} {} answers; {} present, {} missing, {unextracted} not extracted",
            total.copied, total.present, total.missing
        );
    }
    Ok(std::process::ExitCode::SUCCESS)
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
async fn run_index_sync(
    source: ConfigSource,
    args: SyncArgs,
    rebuild: bool,
    update: bool,
) -> anyhow::Result<std::process::ExitCode> {
    let selectors = args.selectors.union();
    selectors.require_selection()?;
    let run = SyncRun {
        dry_run: args.selectors.dry_run,
        json: args.selectors.json,
        force: args.force,
        rebuild,
        update,
    };
    sync_collection(source, &selectors, &args.indexes.index, run).await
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
    let concurrency = print_header("laboro index eval", file.as_deref(), &resolved, profiles.clone(), args.json);
    // Queries run one after another.
    let reporter = Reporter::stderr(Work::new(concurrency).priced(resolved.price_book()).targets("search", "queries"));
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
    let filters = SemanticFilters {
        filter: args.filter,
        ..SemanticFilters::default()
    };
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let searcher = mcp::server::semantic_search(&resolved).map_err(anyhow::Error::msg)?;
    let profile = searcher.profile(args.profile.as_deref())?.name.clone();
    print_header("laboro index search", file.as_deref(), &resolved, vec![profile.clone()], args.json);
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
        print!("{}", render_hits(&searched.hits, Stream::Stdout.look(), Stream::Stdout.width()));
        if let Some(abstention) = &abstention {
            println!("{}", output::log(Level::Note, abstention, Stream::Stdout));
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

/// One block per hit, separated by blank lines: the rank and title (bold), a dim line with the item
/// key, level, score, first creator and pages, the section, the link, the matched elements, and the
/// excerpt in italics behind a bar. Lines are cut to `width` and the excerpt is wrapped to it.
fn render_hits(hits: &[SearchHit], look: Look, width: Option<usize>) -> String {
    let rank_width = hits.len().to_string().len();
    let indent = " ".repeat(rank_width + 2);
    let fit = |line: String| match width {
        Some(width) => console::truncate_str(&line, width, "…").into_owned(),
        None => line,
    };
    let mut blocks = Vec::new();
    for (rank, hit) in hits.iter().enumerate() {
        let mut lines = Vec::new();
        let title = safe_text(hit.title.as_deref().unwrap_or("(untitled)"));
        let rank = look.paint(&format!("{:>rank_width$}.", rank + 1), Style::new().bold());
        lines.push(fit(format!("{rank} {}", look.paint(&title, Style::new().bold()))));
        // `Last et al. 2006`: the first creator's last name.
        let last_name = |name: &str| safe_text(name.split(',').next().unwrap_or(name).trim());
        let creators = match hit.creators.as_slice() {
            [] => None,
            [one] => Some(last_name(one)),
            [first, ..] => Some(format!("{} et al.", last_name(first))),
        };
        let byline = [creators, hit.year.map(|year| year.to_string())].into_iter().flatten().collect::<Vec<_>>();
        let meta: Vec<String> = [
            (!byline.is_empty()).then(|| byline.join(" ")),
            pages_text(&hit.pages),
            Some(hit.item_key.clone()),
            Some(format!("{} {:.4}", hit.level.as_str(), hit.score)),
        ]
        .into_iter()
        .flatten()
        .collect();
        lines.push(fit(format!("{indent}{}", look.paint(&meta.join(" · "), crate::theme::muted()))));
        if !hit.heading_path.is_empty() {
            lines.push(fit(format!("{indent}{}", safe_text(&hit.heading_path.join(" › ")))));
        }
        if let Some(links) = &hit.links {
            let link = links.pages.first().unwrap_or(&links.item);
            lines.push(fit(format!("{indent}{}", look.linkify(link))));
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
            lines.push(fit(format!("{indent}{} {}", look.paint("matched", crate::theme::muted()), matched.join("; "))));
        }
        let text = hit.text.as_deref().or(hit.abstract_note.as_deref()).unwrap_or_default();
        let words = safe_text(text).split_whitespace().collect::<Vec<_>>().join(" ");
        let mut excerpt: String = words.chars().take(EXCERPT_CHARS).collect();
        if words.chars().count() > EXCERPT_CHARS {
            excerpt = format!("{}…", excerpt.trim_end());
        }
        let bar = look.paint("│", crate::theme::muted());
        let room = width.map(|width| width.saturating_sub(indent.len() + 2));
        for line in wrap(&excerpt, room) {
            lines.push(format!("{indent}{bar} {}", look.paint(line, Style::new().italic())));
        }
        blocks.push(lines.join("\n"));
    }
    blocks.into_iter().map(|block| format!("{block}\n")).collect::<Vec<_>>().join("\n")
}

/// `p. 4`, `pp. 4–6` for a run of pages, `pp. 4, 7` otherwise; `None` without pages.
fn pages_text(pages: &[u64]) -> Option<String> {
    match pages {
        [] => None,
        [page] => Some(format!("p. {page}")),
        [first, .., last] if pages.windows(2).all(|pair| pair[1] == pair[0] + 1) => Some(format!("pp. {first}–{last}")),
        _ => Some(format!("pp. {}", pages.iter().map(u64::to_string).collect::<Vec<_>>().join(", "))),
    }
}

/// `text` in lines of at most `width` characters, broken between words (a longer word is split);
/// one line without a width.
fn wrap(text: &str, width: Option<usize>) -> Vec<&str> {
    let Some(width) = width.filter(|width| *width > 0) else {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![text]
        };
    };
    let mut lines = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest.char_indices().nth(width).map_or(rest.len(), |(at, _)| at);
        if end == rest.len() {
            lines.push(rest);
            break;
        }
        let cut = if rest[end..].starts_with(' ') {
            end
        } else {
            rest[..end].rfind(' ').filter(|at| *at > 0).unwrap_or(end)
        };
        lines.push(rest[..cut].trim_end());
        rest = rest[cut..].trim_start();
    }
    lines
}

/// `index status`: report the configuration, Qdrant, coverage and caches; exit 1 if a section failed.
async fn run_index_status(source: ConfigSource, args: StatusArgs) -> anyhow::Result<std::process::ExitCode> {
    let mut selectors = args.scope.union();
    if selectors.require_selection().is_err() {
        selectors.all = true;
    }
    let file = config_file(&source);
    let resolved = load_config(source)?;
    if args.tag && !resolved.tags().states {
        anyhow::bail!("--tag needs `states = true` in [tags]");
    }
    // The spinner goes to stderr on a terminal only, and never with `--json`.
    let reporter = (!args.json).then(|| Reporter::stderr(Work::default()));
    let progress: &dyn Progress = match &reporter {
        Some(reporter) => reporter,
        None => &NoProgress,
    };
    let report = status::gather(file.as_deref(), &resolved, &selectors, &args.indexes.index, args.tag, progress).await;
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

/// The flags of one `index sync` or `index rebuild` run.
#[derive(Debug, Clone, Copy)]
struct SyncRun {
    dry_run: bool,
    json: bool,
    force: bool,
    rebuild: bool,
    update: bool,
}

async fn sync_collection(
    source: ConfigSource,
    selectors: &SelectorUnion,
    index_names: &[String],
    run: SyncRun,
) -> anyhow::Result<std::process::ExitCode> {
    let SyncRun {
        dry_run,
        json,
        force,
        rebuild,
        update,
    } = run;
    let file = config_file(&source);
    let resolved = load_config(source)?;
    let title = if rebuild {
        "laboro index rebuild"
    } else {
        "laboro index sync"
    };
    let concurrency = print_header(title, file.as_deref(), &resolved, Vec::new(), json);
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
    // A dry run's plan is its output, so it goes to stdout, with only the planning spinner live;
    // with `--json` the rows go to stderr and the counts to stdout.
    let reporter = match (dry_run, json) {
        (true, false) => Reporter::stdout(),
        (true, true) => Reporter::stderr(Work::default()),
        (false, _) => Reporter::stderr(Work::new(concurrency).priced(resolved.price_book())),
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
        tags: resolved.tags(),
    };
    let mode = if dry_run {
        sync::Mode::DryRun {
            force,
            rebuild,
            update,
        }
    } else {
        sync::Mode::Write {
            embedders: &embedders,
            cache: &cache,
            enricher: enricher.as_ref(),
            force,
            rebuild,
            update,
        }
    };
    let started = std::time::Instant::now();
    let summary = sync::run(&service, &store, &settings, selectors, mode, &reporter).await;
    reporter.finish();
    let summary = summary?;
    if !dry_run {
        let command = if rebuild {
            "rebuild"
        } else {
            "sync"
        };
        record_usage(resolved.usage_log(), &summary.spent, command).await;
    }
    let prices = resolved.price_book();
    if json {
        let output = serde_json::json!({
            "dry_run": dry_run,
            "summary": &summary,
            "usage": summary.spent.report(&prices),
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(exit_code(summary.is_failure()));
    }
    if dry_run {
        println!("{}", summary.line(true));
        return Ok(exit_code(summary.is_failure()));
    }
    let rows = spend::indexing_rows(&summary.spent, &prices);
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
    let since = args.since;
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

/// `--filter`: a JSON filter object, checked as `zotero_semantic_search` checks it.
fn parse_filter(text: &str) -> anyhow::Result<CheckedFilter> {
    let value: serde_json::Value = serde_json::from_str(text).context("not valid JSON")?;
    Ok(crate::semantic::filter::check(&value)?)
}

/// `--since`: a date (midnight UTC) or an RFC 3339 time.
fn parse_since(value: &str) -> anyhow::Result<chrono::DateTime<chrono::Utc>> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d") {
        return Ok(date.and_time(chrono::NaiveTime::MIN).and_utc());
    }
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .map(|time| time.with_timezone(&chrono::Utc))
        .map_err(|_| anyhow::anyhow!("expected a date (YYYY-MM-DD) or an RFC 3339 time"))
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
) -> anyhow::Result<ExtractService> {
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
        resolved.tags().exclude.clone(),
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
        EnrichStatus::Declined => (Change::Same, "declined"),
    }
}

/// Field values are shown up to this many characters in conflict lines.
const VALUE_CHARS: usize = 60;

pub(super) fn short_value(value: &serde_json::Value) -> String {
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
/// conflict, its PDF row and its warnings; a declined item's row alone.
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
    if result.status == EnrichStatus::Declined {
        return item_rows(&row, &[], &[]);
    }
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
        scope: None,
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
    use std::io::IsTerminal as _;

    if args.interactive && !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        let message = "--interactive needs a terminal on stdin and stdout";
        eprintln!("{}", output::log(Level::Error, message, Stream::Stderr));
        return Ok(std::process::ExitCode::from(2));
    }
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
        scope: None,
    };
    let context = ItemContext::new(source, args.json, &args.write_backend).await?;
    // The reviewed items' lines are printed as they are written; the rest with the report.
    let printed = std::sync::Mutex::new(Vec::<String>::new());
    let prompt = review::Prompt::new();
    let decide = |result: &EnrichResult, left: usize| {
        context.finish();
        tokio::task::block_in_place(|| prompt.decide(result, left)).unwrap_or_else(|error| {
            eprintln!(
                "{}",
                output::log(Level::Error, &format!("reading the terminal failed: {error}"), Stream::Stderr)
            );
            operation::Decision::Stop
        })
    };
    let done = |result: &EnrichResult| {
        let _ = prompt.written();
        print!("{}", enrich_line(result));
        let _ = std::io::Write::flush(&mut std::io::stdout());
        if let Some(key) = &result.key {
            printed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(key.clone());
        }
    };
    let review = operation::Review {
        decide: &decide,
        done: &done,
    };
    let report = operation::enrich(
        &context.zotero,
        &context.translator,
        &context.catalog,
        &request,
        args.interactive.then_some(&review),
        &|phase| context.progress(phase),
    )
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
    let printed = printed.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    print_item_report(&report, &summary, args.json, |result| match &result.key {
        Some(key) if printed.contains(key) => String::new(),
        _ => enrich_line(result),
    })?;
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
            TargetStatus::Excluded => (Change::Same, "excluded".to_owned()),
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
        count(|status| matches!(status, TargetStatus::Skipped | TargetStatus::Excluded)),
        count(|status| matches!(status, TargetStatus::Unavailable(_))),
    );
    output
}

/// The `--json` form of an extraction plan: one object per target, with the labels of
/// [`render_plan`], and the totals.
fn plan_json(plan: &ExtractPlan) -> serde_json::Value {
    let targets: Vec<serde_json::Value> = plan
        .rows
        .iter()
        .map(|row| {
            if let Some(selector) = &row.selector {
                return serde_json::json!({"status": "lookup_failed", "selector": selector});
            }
            let (status, source, reason) = match row.status {
                TargetStatus::Cached => ("cached", None, None),
                TargetStatus::NeedsExtraction(source) => ("needs_extraction", Some(source), None),
                TargetStatus::Skipped => ("skipped", None, None),
                TargetStatus::Excluded => ("excluded", None, None),
                TargetStatus::Unavailable(reason) => ("unavailable", None, Some(reason)),
            };
            serde_json::json!({
                "status": status,
                "source": source,
                "reason": reason,
                "parent_key": row.parent_key,
                "parent_title": row.parent_title,
                "attachment_key": row.attachment_key,
                "attachment_title": row.attachment_title,
                "filename": row.filename.as_deref().map(safe_filename),
                "size": row.byte_length,
            })
        })
        .collect();
    let count = |wanted: fn(&TargetStatus) -> bool| plan.rows.iter().filter(|row| wanted(&row.status)).count();
    serde_json::json!({
        "targets": targets,
        "summary": {
            "targets": plan.rows.len(),
            "cached": count(|status| matches!(status, TargetStatus::Cached)),
            "needs_extraction": count(|status| matches!(status, TargetStatus::NeedsExtraction(_))),
            "skipped": count(|status| matches!(status, TargetStatus::Skipped | TargetStatus::Excluded)),
            "unavailable": count(|status| matches!(status, TargetStatus::Unavailable(_))),
        },
    })
}

/// The generated part of `docs/cli.md`: a section per command with its about, usage line,
/// subcommands and arguments, from the parser itself.
#[cfg(test)]
mod reference {
    use std::fmt::Write as _;

    use clap::CommandFactory as _;

    /// The lines around the generated part of `docs/cli.md`.
    pub(super) const START: &str =
        "<!-- Generated from src/delivery/cli.rs: UPDATE_CLI_DOCS=1 cargo nextest run cli_reference -->";
    pub(super) const END: &str = "<!-- End of the generated reference -->";

    pub(super) fn markdown() -> String {
        let mut root = super::Cli::command();
        root.build();
        let mut out = String::new();
        section(&mut out, &root, 0);
        out
    }

    fn section(out: &mut String, command: &clap::Command, depth: usize) {
        let name = command.get_bin_name().unwrap_or(command.get_name());
        let heading = if depth < 2 {
            "##"
        } else {
            "###"
        };
        let _ = writeln!(out, "{heading} `{name}`\n");
        if let Some(about) = command.get_long_about().or(command.get_about()) {
            let _ = writeln!(out, "{about}\n");
        }
        let usage = command.clone().render_usage().to_string();
        let _ = writeln!(out, "```text\n{}\n```\n", usage.trim());
        let subcommands: Vec<&clap::Command> =
            command.get_subcommands().filter(|sub| !sub.is_hide_set() && sub.get_name() != "help").collect();
        if !subcommands.is_empty() {
            let _ = writeln!(out, "| Command | Description |\n| --- | --- |");
            for sub in &subcommands {
                let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
                let _ = writeln!(out, "| `{}` | {} |", sub.get_name(), cell(&about));
            }
            out.push('\n');
        }
        // Global options are listed once, at the top.
        let arguments: Vec<&clap::Arg> = command
            .get_arguments()
            .filter(|arg| !arg.is_hide_set() && !matches!(arg.get_id().as_str(), "help" | "version"))
            .filter(|arg| depth == 0 || !arg.is_global_set())
            .collect();
        if !arguments.is_empty() {
            let _ = writeln!(out, "| Argument | Description |\n| --- | --- |");
            for arg in arguments {
                let _ = writeln!(out, "| `{}` | {} |", label(arg), cell(&description(arg)));
            }
            out.push('\n');
        }
        for sub in subcommands {
            section(out, sub, depth + 1);
        }
    }

    /// `-v, --verbose...`, `--limit <LIMIT>`, `<QUERY>`.
    fn label(arg: &clap::Arg) -> String {
        let mut names: Vec<String> = arg.get_short().map(|short| format!("-{short}")).into_iter().collect();
        names.extend(arg.get_long().map(|long| format!("--{long}")));
        let takes_values = arg.get_action().takes_values();
        let values: Vec<String> = if takes_values {
            arg.get_value_names()
                .map(|value_names| value_names.iter().map(|value| format!("<{value}>")).collect())
                .unwrap_or_else(|| vec![format!("<{}>", arg.get_id().as_str().to_uppercase())])
        } else {
            Vec::new()
        };
        let mut label = names.join(", ");
        if !values.is_empty() {
            if !label.is_empty() {
                label.push(' ');
            }
            label.push_str(&values.join(" "));
        }
        let repeated = matches!(arg.get_action(), clap::ArgAction::Count | clap::ArgAction::Append)
            || arg.get_num_args().is_some_and(|range| range.max_values() > 1);
        if repeated {
            label.push_str("...");
        }
        label
    }

    /// The help, then the possible values and the default in parentheses.
    fn description(arg: &clap::Arg) -> String {
        let text = arg.get_long_help().or(arg.get_help()).map(ToString::to_string).unwrap_or_default();
        if !arg.get_action().takes_values() {
            return text;
        }
        let mut notes = Vec::new();
        let values: Vec<String> = arg
            .get_possible_values()
            .iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| format!("`{}`", value.get_name()))
            .collect();
        if !values.is_empty() {
            notes.push(values.join(", "));
        }
        let defaults: Vec<String> =
            arg.get_default_values().iter().map(|value| value.to_string_lossy().into_owned()).collect();
        if !defaults.is_empty() {
            notes.push(format!("default `{}`", defaults.join(" ")));
        }
        if notes.is_empty() {
            text
        } else {
            format!("{text} ({})", notes.join("; "))
        }
    }

    /// Text that is safe in a table cell.
    fn cell(text: &str) -> String {
        text.replace('|', "\\|").replace('\n', " ")
    }
}

#[cfg(test)]
mod delivery_contract_tests {
    use super::*;
    use crate::semantic::extract::TargetRow;

    fn search_hit(level: crate::semantic::profiles::Level, text: &str) -> SearchHit {
        SearchHit {
            links: None,
            score: 0.81234,
            level,
            item_key: "ABCD2345".into(),
            title: Some("Can History Be Open Source?".into()),
            creators: vec!["Rosenzweig, Roy".into(), "Cohen, Dan".into()],
            year: Some(2006),
            item_type: None,
            abstract_note: None,
            attachment_key: None,
            heading_path: Vec::new(),
            pages: Vec::new(),
            text: Some(text.into()),
            matched: Vec::new(),
            resources: Vec::new(),
            section: None,
            attachments: Vec::new(),
            attachment_md5: None,
            references: Vec::new(),
        }
    }

    #[test]
    fn search_hits_render_as_blocks_fitted_to_the_width() {
        use crate::semantic::profiles::Level;
        let mut chunk = search_hit(
            Level::Chunk,
            "History is written by many hands,\nand the excerpt of a passage is wrapped to the width of the terminal.",
        );
        chunk.heading_path = vec!["3 Methods".into(), "3.2 Reconstruction".into()];
        chunk.pages = vec![117, 118];
        chunk.links = Some(crate::semantic::search::HitLinks {
            item: "zotero://select/library/items/ABCD2345".into(),
            pdf: None,
            pages: vec!["zotero://open-pdf/library/items/PDFKEY01?page=117".into()],
        });
        chunk.matched = vec![crate::semantic::search::MatchedElement {
            kind: crate::semantic::mineru::references::RefKind::Figure,
            labels: vec!["3".into()],
            content: String::new(),
            description: None,
            page: 117,
            image: None,
        }];
        let mut document = search_hit(Level::Document, "");
        document.text = None;
        document.abstract_note = Some("A short abstract.".into());
        document.creators.truncate(1);
        let styled = render_hits(&[chunk.clone(), document.clone()], Look::COLOURS, Some(60));
        let italic = console::style("A short abstract.").italic().force_styling(true).to_string();
        assert!(styled.contains(&italic), "the excerpt is italic: {styled:?}");
        let bold = console::style("Can History Be Open Source?").bold().force_styling(true).to_string();
        assert!(styled.contains(&bold), "the title is bold: {styled:?}");
        insta::assert_snapshot!(render_hits(&[chunk, document], Look::PLAIN, Some(60)), @"
        1. Can History Be Open Source?
           Rosenzweig et al. 2006 · pp. 117–118 · ABCD2345 · chunk …
           3 Methods › 3.2 Reconstruction
           zotero://open-pdf/library/items/PDFKEY01?page=117
           matched figure 3
           │ History is written by many hands, and the excerpt of a
           │ passage is wrapped to the width of the terminal.

        2. Can History Be Open Source?
           Rosenzweig 2006 · ABCD2345 · document 0.8123
           │ A short abstract.
        ");
    }

    #[test]
    fn page_runs_read_as_ranges_and_excerpts_wrap_between_words() {
        assert_eq!(pages_text(&[]), None);
        assert_eq!(pages_text(&[4]).as_deref(), Some("p. 4"));
        assert_eq!(pages_text(&[4, 5, 6]).as_deref(), Some("pp. 4–6"));
        assert_eq!(pages_text(&[4, 7]).as_deref(), Some("pp. 4, 7"));
        assert_eq!(wrap("one two three", Some(7)), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", Some(4)), ["abcd", "efgh", "ij"], "a long word is split");
        assert_eq!(wrap("one two three", None), ["one two three"]);
        assert!(wrap("", Some(5)).is_empty());
    }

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
        assert_eq!(args.sync.selectors.scope.item, ["A", "B", "C"]);
        assert_eq!(args.sync.selectors.scope.collection, ["X", "Y"]);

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

    /// `mcp --scope` is repeatable and wins over `LABORO_MCP_SCOPE`, which is comma-separated.
    #[test]
    fn mcp_scope_comes_from_the_flags_else_the_variable() {
        let Command::Mcp(args) = parse(&["mcp", "--scope", "Thesis", "--scope", "AB12CD34"]) else {
            panic!("mcp");
        };
        assert_eq!(mcp_scope(args.scope, Some("Other".into())), ["Thesis", "AB12CD34"]);
        assert_eq!(mcp_scope(Vec::new(), Some(" Thesis, Chapter 2 ,,".into())), ["Thesis", "Chapter 2"]);
        assert!(mcp_scope(Vec::new(), None).is_empty());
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

    /// `docs/cli.md` holds the reference generated from the parser; `UPDATE_CLI_DOCS=1` rewrites it.
    #[test]
    fn cli_reference_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/cli.md");
        let current = std::fs::read_to_string(&path).expect("docs/cli.md");
        let (head, rest) = current.split_once(reference::START).expect("start marker");
        let (_, tail) = rest.split_once(reference::END).expect("end marker");
        let expected = format!("{head}{}\n\n{}{}{tail}", reference::START, reference::markdown(), reference::END);
        if std::env::var_os("UPDATE_CLI_DOCS").is_some_and(|value| value == "1") {
            std::fs::write(&path, &expected).expect("write docs/cli.md");
        } else {
            assert!(
                current == expected,
                "docs/cli.md is out of date: run UPDATE_CLI_DOCS=1 cargo nextest run cli_reference"
            );
        }
    }

    /// Missing selections and invalid `--since` or `--filter` values are usage errors (exit 2),
    /// caught before any command runs; `index status` and `item list` default to the whole library.
    #[test]
    fn usage_errors_are_parse_errors() {
        use clap::Parser as _;
        use clap::error::ErrorKind;
        let kind = |args: &[&str]| {
            Cli::try_parse_from(std::iter::once("laboro").chain(args.iter().copied()))
                .err()
                .map(|error| (error.kind(), error.exit_code()))
        };
        let missing = Some((ErrorKind::MissingRequiredArgument, 2));
        for command in ["extract", "sync", "rebuild"] {
            assert_eq!(kind(&["index", command, "--dry-run"]), missing, "index {command}");
            assert_eq!(kind(&["index", command, "--all"]), None, "index {command} --all");
        }
        assert_eq!(kind(&["item", "enrich", "--apply"]), missing);
        assert_eq!(kind(&["item", "enrich", "10.1/x"]), None);
        assert_eq!(kind(&["index", "status"]), None);
        assert_eq!(kind(&["item", "list"]), None);

        let invalid = Some((ErrorKind::ValueValidation, 2));
        assert_eq!(kind(&["usage", "--since", "last week"]), invalid);
        assert_eq!(kind(&["index", "search", "q", "--filter", "{"]), invalid);
        assert_eq!(kind(&["index", "search", "q", "--filter", r#"{"must": [{"key": "nope"}]}"#]), invalid);
        let Command::Usage(args) = parse(&["usage", "--since", "2026-12-01"]) else {
            panic!("usage");
        };
        assert_eq!(args.since.map(|since| since.to_rfc3339()), Some("2026-12-01T00:00:00+00:00".to_owned()));
    }

    /// The JSON plan of `extract --dry-run` counts what the text totals count.
    #[test]
    fn extract_plan_json_counts_statuses() {
        let row = |key: &str, status| TargetRow {
            status,
            filename: Some("/home/me/Zotero/storage/X/paper.pdf".to_owned()),
            ..TargetRow::new("P".to_owned(), key.to_owned())
        };
        let mut failed = TargetRow::new(String::new(), String::new());
        failed.selector = Some("Missing title".to_owned());
        let plan = ExtractPlan {
            rows: vec![
                row("A", TargetStatus::Cached),
                row("B", TargetStatus::NeedsExtraction("local")),
                row("C", TargetStatus::Unavailable("file_missing")),
                failed,
            ],
            parents: Vec::new(),
            withdrawn: Default::default(),
            excluded: Vec::new(),
        };
        let json = plan_json(&plan);
        assert_eq!(
            json["summary"],
            serde_json::json!({"targets": 4, "cached": 1, "needs_extraction": 1, "skipped": 0, "unavailable": 2})
        );
        assert_eq!(json["targets"][1]["source"], "local");
        assert_eq!(json["targets"][1]["filename"], "paper.pdf", "no local paths");
        assert_eq!(json["targets"][3], serde_json::json!({"status": "lookup_failed", "selector": "Missing title"}));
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
