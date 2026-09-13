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
use crate::semantic::planning::{AggregateStatus, CollectionSelection, SelectorUnion};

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
    /// Extract attachments into provider artifact bundles (no writes).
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
    /// Include all descendants of a Zotero collection (repeatable; union).
    #[arg(long = "collection", value_name = "COLLECTION_KEY")]
    pub(crate) collection: Vec<String>,
    /// Include one Zotero item by key (repeatable; union).
    #[arg(long = "item", value_name = "ITEM_KEY")]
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
///
/// `#[allow(dead_code)]`: called only from `main.rs` (the binary target), so
/// this is "dead" in the lib target.
#[allow(dead_code)]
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
/// Planning and extraction execution land with the semantic orchestration
/// phases; this Phase 1 slice loads/validates configuration and the selector
/// grammar, then reports the unimplemented boundary transparently.
///
/// `#[allow(dead_code)]`: called only from `main.rs` (the binary target), so
/// this is "dead" in the lib target.
#[allow(dead_code)]
pub(crate) async fn run_index_extract(selectors: IndexSelectors) -> anyhow::Result<std::process::ExitCode> {
    // Loading validates the typed configuration before any interaction.
    load_config(selectors.config_source())?;
    selectors.union().require_explicit_selection().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    anyhow::bail!(
        "index extract execution requires the semantic orchestration phases \
         of openspec/changes/add-rust-ocr-chunking-pipeline (configuration and \
         selector grammar are active; targets resolved in Phase 2)"
    )
}

/// Add the selected content to the semantic index.
///
/// `#[allow(dead_code)]`: called only from `main.rs` (the binary target), so
/// this is "dead" in the lib target.
#[allow(dead_code)]
pub(crate) async fn run_index_add(
    selectors: IndexSelectors,
    into: Option<String>,
) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(selectors.config_source())?;
    selectors.union().require_explicit_selection().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    // Invalid or physical (non-logical) collection bindings are rejected
    // before any target resolution or side effect.
    resolve_collection(&resolved, into.as_deref())?;
    if selectors.dry_run {
        // No executable targets exist yet in this phase, so the truthful
        // aggregate is no_work rather than a fabricated Complete.
        report(AggregateStatus::NoWork, "dry-run: planning is delivered with the semantic orchestration phases");
        return Ok(std::process::ExitCode::SUCCESS);
    }
    anyhow::bail!(
        "index add execution requires the semantic orchestration phases \
         of openspec/changes/add-rust-ocr-chunking-pipeline (configuration, \
         collection binding, and selector grammar are active)"
    )
}

/// Synchronize tracked index state.
///
/// Phase 1 behavior: with no SQLx ledger (not yet implemented in this phase)
/// there are no tracked scopes, so a valid invocation is `no_work` and exits
/// 0 — including when no semantic collection configuration exists (the
/// ledger-first activation rule). Invalid requests (unknown logical
/// collection) still fail first.
///
/// `#[allow(dead_code)]`: called only from `main.rs` (the binary target), so
/// this is "dead" in the lib target.
#[allow(dead_code)]
pub(crate) async fn run_index_sync(
    selectors: IndexSelectors,
    into: Option<String>,
) -> anyhow::Result<std::process::ExitCode> {
    let resolved = load_config(selectors.config_source())?;
    // Selector input is never silently dropped: the repeats are normalized
    // into the union contract (duplicates discarded) even before a ledger
    // exists, so malformed or inconsistent input still surfaces here.
    let union = selectors.union();
    // The default logical collection may be absent under `index sync` (no
    // semantic collection configuration + no tracked scopes => no_work); an
    // explicit invalid binding remains an invalid request.
    if let Some(explicit) = into.as_deref() {
        resolve_collection(&resolved, Some(explicit))?;
    }
    let scope = if union.all {
        "--all"
    } else if !union.collections.is_empty() || !union.items.is_empty() {
        "selector-scoped"
    } else {
        "unscoped"
    };
    if selectors.dry_run {
        report(
            AggregateStatus::NoWork,
            format!(
                "dry-run ({scope}): no tracked index-state scopes exist yet (the SQLx \
                 ledger lands in a later phase); nothing to synchronize"
            )
            .as_str(),
        );
        return Ok(std::process::ExitCode::SUCCESS);
    }
    report(
        AggregateStatus::NoWork,
        format!(
            "({scope}) no tracked index-state scopes exist yet (the SQLx ledger \
             lands in a later phase); nothing to synchronize"
        )
        .as_str(),
    );
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod delivery_contract_tests {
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
