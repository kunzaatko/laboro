//! CLI argument parsing and subcommand dispatch.
//!
//! This module owns the top-level `Cli` parser, the `Command` /
//! `IndexCommand` subcommands, and the Phase 1 `index extract|add|sync`
//! grammar from `index-cli-selectors`: repeatable set semantics for
//! `--collection`/`--item` with optional `--all`, `--into` for logical Qdrant
//! collection binding on `add`/`sync`, `--dry-run` on every workflow, and the
//! stable exit-code mapping (0 = complete/no-work, 1 = partial/failed;
//! Clap itself exits 2 for usage/parsing errors).
//!
//! This is the delivery boundary for command-line behavior: `main.rs` parses
//! via [`Cli::parse`] and dispatches through the `run_*` helpers. MCP server
//! startup lives in [`super::mcp::server`].

use clap::{Parser, Subcommand};

use super::mcp;
use crate::config::{ConfigSource, ResolvedConfig};
use crate::semantic::extraction::mineru::MineruCliConfig;
use crate::semantic::orchestration::{self, Action, IndexPlan, IndexService, VectorAction, VectorInput, Workflow};
use crate::semantic::planning::{AggregateStatus, CollectionSelection, SelectorUnion};
use crate::zotero::driver::{TransportEnablement, ZoteroDriver};
use std::collections::BTreeMap;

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
    Mcp {
        /// Explicit configuration file; omit to use the platform default
        /// (absent platform default is valid and means built-in defaults).
        #[arg(long = "config", value_name = "PATH")]
        config: Option<std::path::PathBuf>,
    },
    /// Manage the semantic index.
    #[command(subcommand)]
    Index(IndexCommand),
}

/// Subcommands for the `index` command.
///
/// Selector semantics follow `index-cli-selectors`: `--collection` and
/// `--item` are repeatable (set union, later repeats never override earlier
/// ones) and `--all` is optional. `extract` and `add` require at least one
/// selector; `sync` selects the ledger subset intersected with any selectors,
/// treating no selectors as the full subset.
#[derive(Subcommand)]
pub(crate) enum IndexCommand {
    /// Extract attachments into validated artifact bundles and extraction state
    /// (no chunking, embedding or vector writes).
    Extract(IndexSelectors),
    /// Add planned content to the semantic index with optional logical
    /// collection binding.
    Add {
        #[command(flatten)]
        selectors: IndexSelectors,
        /// Bind the operation to one configured *logical* Qdrant collection
        /// (its `[collections.<key>]` grammar key, not the physical Qdrant
        /// collection name). Resolved against configuration before target
        /// resolution; the default logical collection applies when omitted.
        #[arg(long = "into", value_name = "LOGICAL_KEY")]
        into: Option<String>,
    },
    /// Synchronize tracked index state; the default scope is the full ledger
    /// subset of the selected logical Qdrant collection.
    Sync {
        /// Restrict synchronization to the union of these selectors.
        #[command(flatten)]
        selectors: IndexSelectors,
        /// Bind the operation to one configured *logical* Qdrant collection.
        #[arg(long = "into", value_name = "LOGICAL_KEY")]
        into: Option<String>,
    },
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
    /// Include all indexed content in the configured library.
    #[arg(long)]
    pub(crate) all: bool,
    /// Explicit configuration file; omit to use the platform default
    /// (absent platform default is valid and means built-in defaults).
    #[arg(long = "config", value_name = "PATH")]
    pub(crate) config: Option<std::path::PathBuf>,
    /// Plan without executing; never constructs Qdrant/embedding clients.
    #[arg(long = "dry-run")]
    pub(crate) dry_run: bool,
}

impl IndexSelectors {
    fn config_source(&self) -> ConfigSource {
        match &self.config {
            Some(path) => ConfigSource::Explicit(path.clone()),
            None => ConfigSource::Default,
        }
    }

    /// Converts the repeats into the deduplicated selector union contract.
    fn union(&self) -> SelectorUnion {
        SelectorUnion::new(&self.collection, &self.item, self.all)
    }
}

/// Parses the command line, dispatches to the selected command, and maps the
/// outcome to a process exit code (errors are reported on stderr).
pub(crate) async fn run() -> std::process::ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Mcp {
            config,
        } => run_mcp(config).await,
        Command::Index(IndexCommand::Extract(selectors)) => run_index_extract(selectors).await,
        Command::Index(IndexCommand::Add {
            selectors,
            into,
        }) => run_index_add(selectors, into).await,
        Command::Index(IndexCommand::Sync {
            selectors,
            into,
        }) => run_index_sync(selectors, into).await,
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
    crate::config::load(source).map_err(|error| anyhow::anyhow!(error.to_string()))
}

/// Resolves `--into` (or the configured default) to a logical collection.
fn resolve_collection(config: &ResolvedConfig, into: Option<&str>) -> anyhow::Result<CollectionSelection> {
    config.logical_collection_selection(into).map_err(|error| anyhow::anyhow!(error.to_string()))
}

/// Renders one aggregate outcome line for transition overlap visibility.
fn report(status: AggregateStatus, detail: &str) {
    println!("index: {status:?}: {detail}");
}

/// Run the MCP server until the transport closes.
pub(crate) async fn run_mcp(config: Option<std::path::PathBuf>) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(match config {
        Some(path) => ConfigSource::Explicit(path),
        None => ConfigSource::Default,
    })?;
    mcp::serve(resolved).await?;
    Ok(std::process::ExitCode::SUCCESS)
}

/// Extract selected attachments with the built-in MinerU provider defaults.
///
/// Uses the same semantic plan for preview and execution; delivery only renders
/// safe summary facts and maps the aggregate exit status.
pub(crate) async fn run_index_extract(selectors: IndexSelectors) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(selectors.config_source())?;
    let union = selectors.union().require_explicit_selection()?;
    let service = indexing_service(&resolved).await?;
    let plan = service.plan(Workflow::Extract, &union, None, &BTreeMap::new()).await?;
    println!("{}", render_plan(&plan, &BTreeMap::new()));
    if selectors.dry_run {
        return Ok(exit_code(plan.status()));
    }
    let cancel = tokio_util::sync::CancellationToken::new();
    let signal = cancel.clone();
    let listener = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let result = service.execute_extract(plan, &cancel).await;
    listener.abort();
    let outcomes = result?;
    let status = AggregateStatus::from_outcomes(&outcomes);
    for outcome in &outcomes {
        println!(
            "{:?} {}/{}: {} ({})",
            outcome.kind,
            outcome.parent_key,
            outcome.attachment_key,
            safe_text(&outcome.message),
            outcome.reason
        );
    }
    report(status, "extraction stage only; no vector execution");
    Ok(exit_code(status))
}

/// Add the selected content to the semantic index.
pub(crate) async fn run_index_add(
    selectors: IndexSelectors,
    into: Option<String>,
) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(selectors.config_source())?;
    selectors.union().require_explicit_selection().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let selection = resolve_collection(&resolved, into.as_deref())?;
    let vectors = selected_vectors(&resolved, &selection)?;
    let service = indexing_service(&resolved).await?;
    let plan = service.plan(Workflow::Add, &selectors.union(), Some(selection), &vectors).await?;
    println!("{}", render_plan(&plan, &vectors));
    if !selectors.dry_run && plan.requires_vector_execution() {
        return Err(orchestration::IndexError::VectorExecutionUnavailable.into());
    }
    Ok(exit_code(plan.status()))
}

/// Synchronize tracked index state.
///
/// Inspect the ledger before constructing source clients. The absence of
/// tracked scopes is genuine no-work; nonempty vector execution is deferred.
pub(crate) async fn run_index_sync(
    selectors: IndexSelectors,
    into: Option<String>,
) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(selectors.config_source())?;
    let selection = if into.is_some() || resolved.semantic_vector().collections.is_some() {
        Some(resolve_collection(&resolved, into.as_deref())?)
    } else {
        None
    };
    if !orchestration::has_tracked_scopes(
        &resolved.storage().state_path,
        resolved.try_library_identity()?,
        selection.as_ref().map(|value| value.logical_key.as_str()),
    )
    .await?
    {
        report(AggregateStatus::NoWork, "no tracked targets in the selected collection");
        return Ok(std::process::ExitCode::SUCCESS);
    }
    let selection =
        selection.ok_or_else(|| anyhow::anyhow!("tracked scopes require semantic collection configuration"))?;
    let vectors = selected_vectors(&resolved, &selection)?;
    let service = indexing_service(&resolved).await?;
    let plan = service.plan(Workflow::Sync, &selectors.union(), Some(selection), &vectors).await?;
    println!("{}", render_plan(&plan, &vectors));
    if !selectors.dry_run && plan.requires_vector_execution() {
        return Err(orchestration::IndexError::VectorExecutionUnavailable.into());
    }
    Ok(exit_code(plan.status()))
}

fn exit_code(status: AggregateStatus) -> std::process::ExitCode {
    std::process::ExitCode::from(status.exit_code() as u8)
}

async fn indexing_service(resolved: &ResolvedConfig) -> anyhow::Result<IndexService<ZoteroDriver>> {
    use secrecy::ExposeSecret;
    let secret = resolved.zotero_api_secret()?.map(|secret| secret.expose_secret().to_owned());
    let source = ZoteroDriver::new(&resolved.zotero_capability_value(secret)?, TransportEnablement::all()).await?;
    let raw = resolved.mineru();
    let config = MineruCliConfig {
        extra_args: raw.extra_args.clone(),
        timeout: if raw.timeout_seconds == 0 {
            None
        } else {
            Some(std::time::Duration::from_secs(raw.timeout_seconds))
        },
        ..Default::default()
    };
    Ok(IndexService::new(source, resolved.storage().clone(), config)?)
}

fn selected_vectors(
    resolved: &ResolvedConfig,
    selection: &CollectionSelection,
) -> anyhow::Result<BTreeMap<String, VectorInput>> {
    let semantic = resolved.semantic_vector();
    let collection = semantic
        .collections
        .as_ref()
        .and_then(|collections| collections.entries.get(&selection.logical_key))
        .ok_or_else(|| anyhow::anyhow!("unknown logical collection"))?;
    let Some(bindings) = &collection.vectors else {
        return Ok(BTreeMap::new());
    };
    let embedding = semantic
        .embedding
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("vector profiles require embedding configuration"))?;
    Ok(orchestration::vector_inputs(bindings, embedding)?)
}

fn safe_text(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}
fn safe_filename(value: &str) -> String {
    safe_text(value.rsplit(['/', '\\', ':']).next().unwrap_or("(unknown)"))
}

/// Terraform-style rendering belongs exclusively to delivery. No raw local
/// paths, configuration secrets, or complete payloads are included.
fn render_plan(plan: &IndexPlan, vectors: &BTreeMap<String, VectorInput>) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    let profiles: std::collections::BTreeSet<_> = vectors.values().map(|vector| safe_text(&vector.profile)).collect();
    let _ = writeln!(
        output,
        "Index plan: {:?}; provider=mineru@3.4.5; chunker=mineru-layout@1; profiles={}",
        plan.workflow,
        profiles.into_iter().collect::<Vec<_>>().join(",")
    );
    if let Some(collection) = &plan.collection {
        let _ = writeln!(
            output,
            "Collection: {} -> {}; embedding/Qdrant are execution-only and unavailable in this phase",
            safe_text(&collection.logical_key),
            safe_text(&collection.qdrant_name)
        );
    }
    for warning in &plan.warnings {
        let _ = writeln!(output, "Warning: {}", safe_text(warning));
    }
    for row in &plan.rows {
        if let Some(selector) = &row.selector {
            let _ = writeln!(output, "! resolve_item selector={} reason={}", safe_text(selector), row.reason);
            continue;
        }
        let library = format!("{}/{}", row.library.library_type, row.library.library_id);
        let (marker, operation) = match row.action {
            Action::Extract => ("+", "extract"),
            Action::Reuse => ("=", "reuse"),
            Action::RebuildChunks => ("~", "rechunk"),
            Action::ReplacePayload => ("~", "replace_payload"),
            Action::Unchanged => ("=", "unchanged"),
            Action::Remove => ("-", "remove"),
            Action::Blocked => ("!", "blocked"),
            Action::Skipped => ("=", "skipped"),
        };
        let vector_work = row
            .vectors
            .iter()
            .map(|work| {
                format!(
                    "{}:{:?}:{}",
                    safe_text(&work.name),
                    work.action,
                    work.count.map(|value| value.to_string()).unwrap_or_else(|| "unknown_after_extraction".into())
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let _ = writeln!(
            output,
            "{marker} {operation} library={} parent={} ({}) attachment={} ({}) into={} source={} filename={} bytes={} cache={} chunks={} vectors=[{}] tokens={} reason={}",
            library,
            row.parent_key,
            safe_text(row.parent_title.as_deref().unwrap_or("(untitled)")),
            row.attachment_key,
            safe_text(row.attachment_title.as_deref().unwrap_or("(untitled)")),
            safe_text(row.logical_collection.as_deref().unwrap_or("-")),
            row.source_kind,
            row.filename.as_deref().map(safe_filename).unwrap_or_else(|| "unknown".into()),
            row.byte_length.map(|value| value.to_string()).unwrap_or_else(|| "unknown".into()),
            if matches!(row.action, Action::Remove | Action::Skipped) {
                "not_required"
            } else if row.action == Action::Blocked {
                "unknown"
            } else if row.source_kind == "cache" {
                "reuse"
            } else {
                "required"
            },
            if matches!(row.action, Action::Remove | Action::Skipped) {
                "not_applicable".into()
            } else {
                row.chunk_count.map(|value| value.to_string()).unwrap_or_else(|| "unknown_after_extraction".into())
            },
            vector_work,
            if plan.workflow == Workflow::Extract || matches!(row.action, Action::Remove | Action::Skipped) {
                "not_applicable"
            } else {
                "unknown_execution_only"
            },
            row.reason
        );
    }
    let extract = plan.rows.iter().filter(|row| row.action == Action::Extract).count();
    let reuse = plan.rows.iter().filter(|row| row.source_kind == "cache").count();
    let chunks: usize = plan.rows.iter().filter_map(|row| row.chunk_count).sum();
    let total = |kind| {
        plan.rows
            .iter()
            .flat_map(|row| row.vectors.iter())
            .filter(|work| work.action == kind)
            .filter_map(|work| work.count)
            .sum::<usize>()
    };
    let point_deletions = if plan.rows.iter().any(|row| row.action == Action::Remove && row.point_deletions.is_none()) {
        "unknown".into()
    } else {
        plan.rows.iter().filter_map(|row| row.point_deletions).sum::<usize>().to_string()
    };
    let embedding_requests = if plan.workflow == Workflow::Extract
        || plan
            .rows
            .iter()
            .flat_map(|row| row.vectors.iter())
            .all(|work| matches!(work.action, VectorAction::Unchanged | VectorAction::Remove))
    {
        "0"
    } else {
        "unknown_execution_only"
    };
    let _ = writeln!(
        output,
        "Totals: targets={} lookup_failures={} extraction={} reuse={} known_chunks={} payload_replacements={} vector_additions={} vector_updates={} vector_removals={} point_deletions={} unchanged={} blocked={} embedding_requests={} tokens_exact=0 tokens_approximate=0 unknown_after_extraction={}",
        plan.rows.iter().filter(|row| row.selector.is_none()).count(),
        plan.rows.iter().filter(|row| row.selector.is_some()).count(),
        extract,
        reuse,
        chunks,
        plan.rows.iter().filter(|row| row.action == Action::ReplacePayload).count(),
        total(VectorAction::Add),
        total(VectorAction::Update),
        total(VectorAction::Remove),
        point_deletions,
        plan.rows.iter().filter(|row| row.action == Action::Unchanged).count(),
        plan.rows.iter().filter(|row| row.action == Action::Blocked).count(),
        embedding_requests,
        plan.rows
            .iter()
            .filter(|row| row.chunk_count.is_none()
                && !matches!(row.action, Action::Remove | Action::Skipped | Action::Blocked))
            .count()
    );
    let _ = writeln!(output, "Plan outcome: {:?}", plan.status());
    output
}

#[cfg(test)]
mod delivery_contract_tests {
    #[test]
    fn preview_renderer_is_deterministic_and_does_not_render_local_paths_or_control_sequences() {
        use crate::semantic::orchestration::{Action, IndexPlan, PlanRow, Workflow};
        use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};
        let row = PlanRow {
            library: LibraryIdentity::new(LibraryType::Users, 42),
            parent_key: "PRNT2345".into(),
            attachment_key: "ATCH2345".into(),
            selector: None,
            parent_title: Some("Research\nStudy\u{1b}[31m".into()),
            attachment_title: Some("Paper".into()),
            logical_collection: Some("research".into()),
            action: Action::Extract,
            source_kind: "web-binary",
            filename: Some("C:\\private\\paper.pdf".into()),
            byte_length: None,
            chunk_count: None,
            point_deletions: None,
            vectors: Vec::new(),
            reason: "extraction_required",
        };
        let plan = IndexPlan::rendering_fixture(
            Workflow::Add,
            Some(super::CollectionSelection {
                logical_key: "research".into(),
                qdrant_name: "physical".into(),
            }),
            vec![row],
        );
        let output = super::render_plan(&plan, &std::collections::BTreeMap::new());
        assert_eq!(output, super::render_plan(&plan, &std::collections::BTreeMap::new()));
        assert!(output.contains("+ extract library=users/42"));
        assert!(output.contains("filename=paper.pdf"));
        assert!(output.contains("unknown_after_extraction"));
        assert!(output.contains("embedding/Qdrant are execution-only"));
        assert!(!output.contains("private"));
        assert!(!output.contains('\u{1b}'));
        assert!(!output.contains("Research\n"));
        assert!(output.ends_with("Plan outcome: Complete\n"));
        let mut removed = plan.rows[0].clone();
        removed.action = Action::Remove;
        removed.reason = "confirmed_removed";
        removed.point_deletions = Some(2);
        removed.vectors = vec![
            super::orchestration::VectorWork {
                name: "text".into(),
                action: super::VectorAction::Remove,
                count: Some(2),
            },
            super::orchestration::VectorWork {
                name: "retired".into(),
                action: super::VectorAction::Remove,
                count: Some(1),
            },
        ];
        let removal = IndexPlan::rendering_fixture(Workflow::Sync, plan.collection.clone(), vec![removed]);
        let output = super::render_plan(&removal, &std::collections::BTreeMap::new());
        assert!(output.contains("point_deletions=2"));
        assert!(output.contains("vector_removals=3"));
    }

    #[test]
    fn current_help_uses_collection_names_and_item_titles_not_only_keys() {
        use clap::CommandFactory;
        let mut command = super::Cli::command();
        let extract =
            command.find_subcommand_mut("index").expect("index").find_subcommand_mut("extract").expect("extract");
        let help = extract.render_long_help().to_string();
        assert!(help.contains("COLLECTION_NAME"));
        assert!(help.contains("TITLE_OR_KEY"));
        assert!(!help.contains("(no writes)"));
    }
    use crate::semantic::planning::{AggregateStatus, ReasonCode, SelectorUnion, TargetOutcome, TargetOutcomeKind};

    fn outcome(kind: TargetOutcomeKind) -> TargetOutcome {
        TargetOutcome::new(
            "ZPARENT01".to_owned(),
            "ATTACH01".to_owned(),
            "papers".to_owned(),
            kind,
            ReasonCode::TARGET_UNAVAILABLE,
            "test".to_owned(),
        )
    }

    /// The delivery exit contract: aggregate status maps to process exit codes
    /// and the delivery renders the deterministic completion line for each.
    #[test]
    fn aggregate_and_report_lines_are_deterministic() {
        assert_eq!(AggregateStatus::from_outcomes(&[]), AggregateStatus::NoWork);
        let complete = AggregateStatus::from_outcomes(&[
            outcome(TargetOutcomeKind::Applied),
            outcome(TargetOutcomeKind::Unchanged),
        ]);
        assert_eq!(complete, AggregateStatus::Complete);
        assert_eq!(complete.exit_code(), 0);
        let partial = AggregateStatus::from_outcomes(&[
            outcome(TargetOutcomeKind::Applied),
            outcome(TargetOutcomeKind::RetryableFailed),
            outcome(TargetOutcomeKind::Deleted),
        ]);
        assert_eq!(partial, AggregateStatus::Partial);
        assert_eq!(partial.exit_code(), 1);
        let failed = AggregateStatus::from_outcomes(&[
            outcome(TargetOutcomeKind::TerminalFailed),
            outcome(TargetOutcomeKind::RetryableFailed),
        ]);
        assert_eq!(failed, AggregateStatus::Failed);
        assert_eq!(failed.exit_code(), 1);
    }

    /// Selector repeats collapse into one union (set semantics), so the
    /// delivery never forwards duplicates downstream.
    #[test]
    fn union_semantics_draw_from_runtime() {
        let union = SelectorUnion::new(&["a".to_owned(), "a".to_owned(), "b".to_owned()], &["k".to_owned()], false);
        assert_eq!(union.collections, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(union.items, vec!["k".to_owned()]);
        assert!(!union.all);
        let all_union = SelectorUnion::new(&[], &[], true);
        assert!(all_union.all);
    }
}
