//! Output of the index commands: the configuration header, live progress and the summary.
//!
//! When stderr is a terminal, [`Reporter`] shows a spinner naming the planning step, then a bar
//! per working stage with its time left, an overall row with the share of the estimated total
//! time, and below them a line per item in flight with its clock and stages; result lines are
//! printed above. The [`super::meter`] does the counting and the estimates; this module draws them
//! through `indicatif`, one line per bar, redrawn by a ticker thread every 100 ms while a shown
//! time has tenths of a second (or a wave moves, or a line fades) and every second otherwise.
//! Otherwise it writes the same result lines as plain text with no control sequences. Log lines
//! from `tracing` go through [`init_tracing`]'s writer, which suspends the live display while it
//! writes, so logs never tear it. Colours follow the terminal and `NO_COLOR`.
//!
//! Nothing here prints secrets or the local paths of attachment files: the header shows URLs
//! without credentials and the configuration file's path only.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{IsTerminal as _, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use comfy_table::{CellAlignment, Table, presets::UTF8_FULL_CONDENSED};
use console::{Color, Style};
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressState, ProgressStyle};
use reqwest::Url;
use serde::Serialize;

pub(crate) use super::meter::Concurrency;
use super::meter::{Activity, ExtractPhase, Meter, Spend, StageState, StageView, Target, Track, View};
use crate::config::ResolvedConfig;
use crate::format::{count, duration};
use crate::semantic::profiles::{Composition, ContextPart, VectorConfig, VectorKind};
use crate::semantic::progress::{Change, Lane, Level, MineruEvent, Progress, Row, Stage, Step, TargetId, TargetWeight};
use crate::semantic::usage::{Key, PriceBook, Tally};
use crate::text::safe_text;

/// The live display log lines must suspend, while one is shown.
static ACTIVE: Mutex<Option<MultiProgress>> = Mutex::new(None);

/// The redraw interval: clocks, spinners, waves and fades move at this pace.
const FAST: Duration = Duration::from_millis(100);
/// Events redraw the display at most this often; the ticker does the rest.
const EVENT_REDRAW: Duration = Duration::from_millis(50);
/// A finished item's line stays as it is this long, then fades for [`FADE`] and is removed.
const HOLD: Duration = Duration::from_millis(300);
const FADE: Duration = Duration::from_secs(1);

/// When colours are used, from `--color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ColorChoice {
    // Plain comments: doc comments would become `--help` text.
    // On terminals, unless `NO_COLOR` is set.
    Auto,
    // Always, also into pipes and files.
    Always,
    Never,
}

/// Whether `--quiet` was given; set once by [`init`].
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Applies the global options before anything is printed: colours on both streams, quiet, and the
/// `tracing` subscriber for the verbosity.
pub(crate) fn init(color: ColorChoice, quiet: bool, verbose: u8) {
    if color != ColorChoice::Auto {
        let on = color == ColorChoice::Always;
        console::set_colors_enabled(on);
        console::set_colors_enabled_stderr(on);
    }
    QUIET.store(quiet, std::sync::atomic::Ordering::Relaxed);
    init_tracing(&log_filter(std::env::var("RUST_LOG").ok().as_deref(), verbose));
}

/// Whether progress, notes and summaries on stderr are hidden (`--quiet`).
pub(crate) fn quiet() -> bool {
    QUIET.load(std::sync::atomic::Ordering::Relaxed)
}

/// The `tracing` filter: `RUST_LOG` when set, else errors, raised for Laboro's own logs by each
/// `-v` (other crates stay at warnings at most).
fn log_filter(rust_log: Option<&str>, verbose: u8) -> String {
    if let Some(filter) = rust_log.filter(|filter| !filter.trim().is_empty()) {
        return filter.to_owned();
    }
    match verbose {
        0 => "error".to_owned(),
        1 => "warn".to_owned(),
        2 => "warn,laboro=info".to_owned(),
        3 => "warn,laboro=debug".to_owned(),
        _ => "warn,laboro=trace".to_owned(),
    }
}

/// Whether stderr is a terminal, which selects the live display; never with `--quiet`.
pub(crate) fn stderr_is_terminal() -> bool {
    !quiet() && std::io::stderr().is_terminal()
}

/// Whether stderr gets colours: a terminal without `NO_COLOR` (or `CLICOLOR=0`), as `console`
/// decides it.
fn stderr_colors() -> bool {
    console::colors_enabled_stderr()
}

/// The stream a text block is printed on; styles apply only when that stream shows colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    fn style<D>(self, style: Style, value: D) -> console::StyledObject<D> {
        match self {
            Self::Stdout => style.apply_to(value),
            Self::Stderr => style.for_stderr().apply_to(value),
        }
    }

    /// How lines on this stream are styled: colours as `console` decides them for the stream.
    pub(crate) fn look(self) -> Look {
        match self {
            Self::Stdout => Look {
                colors: console::colors_enabled(),
                greys: false,
            },
            Self::Stderr => Look::stderr(),
        }
    }

    /// The stream's width when it is a terminal: rows are fitted to it.
    pub(crate) fn width(self) -> Option<usize> {
        match self {
            Self::Stdout => console::Term::stdout().size_checked().map(|(_, columns)| usize::from(columns)),
            Self::Stderr => stderr_is_terminal().then(|| terminal_size().1),
        }
    }
}

/// A report or section title: bold on a colour terminal.
pub(crate) fn title(text: &str, stream: Stream) -> String {
    stream.style(Style::new().bold(), text).to_string()
}

/// An estimated value: `≈ $1.20`, `≈ 12 p`, the `≈` dim on a colour terminal. Measured and recorded
/// values go without it.
pub(crate) fn approx(value: &str, stream: Stream) -> String {
    approx_in(value, stream.look())
}

/// [`approx`] in `look`: the live display's estimates.
fn approx_in(value: &str, look: Look) -> String {
    format!("{} {value}", look.paint("≈", crate::theme::muted()))
}

/// The colour of a change: `+` green, `~` yellow, `-` and `!` red, `=` dim.
pub(super) fn change_style(change: Change) -> Style {
    match change {
        Change::Add => Style::new().green(),
        Change::Modify => Style::new().yellow(),
        Change::Delete | Change::Fail => Style::new().red(),
        Change::Same => crate::theme::muted(),
    }
}

/// `text` in the colour of `change` on `stream`, for counts that stand for a change (the coverage
/// of `index status`).
pub(crate) fn changed(text: &str, change: Change, stream: Stream) -> String {
    stream.look().paint(text, change_style(change))
}

/// A plan or result row: its change symbol coloured, an unchanged row dim as a whole, outcomes
/// highlighted (`ok` green, `FAILED` red), and the title shortened so that the row fits `width`.
pub(crate) fn render_row(row: &Row, look: Look, width: Option<usize>) -> String {
    // Linked before the title is shortened, so that a link keeps its whole URL.
    let row = &Row {
        title: row.title.as_deref().map(|title| look.linkify(title)),
        tail: look.linkify(&row.tail),
        ..row.clone()
    };
    let title = match (&row.title, width) {
        (Some(title), Some(width)) => {
            let without = Row {
                title: None,
                ..row.clone()
            };
            let room = width.saturating_sub(console::measure_text_width(&without.to_string()) + 1).max(MIN_TITLE);
            Some(console::truncate_str(title, room, "…").into_owned())
        }
        (title, _) => title.clone(),
    };
    let fitted = Row {
        title,
        ..row.clone()
    };
    if !look.colors {
        return fitted.to_string();
    }
    if row.change == Change::Same {
        return look.paint(&fitted.to_string(), change_style(Change::Same));
    }
    // Outcomes are marked in the tail only, never in a title.
    let tail = fitted
        .tail
        .replace(" ok", &format!(" {}", look.paint("ok", Style::new().green())))
        .replace("FAILED", &look.paint("FAILED", Style::new().red()));
    let row = Row {
        tail,
        ..fitted
    }
    .to_string();
    let rest = row.get(fitted.change.symbol().len_utf8()..).unwrap_or_default();
    format!("{}{rest}", look.paint(&fitted.change.symbol().to_string(), change_style(fitted.change).bold()))
}

/// URL schemes [`Look::linkify`] makes clickable.
const LINK_SCHEMES: [&str; 3] = ["https://", "http://", "zotero://"];

/// The start of an OSC 8 hyperlink sequence, before its parameters.
const OSC8: &str = "\x1b]8;";

/// `url` without trailing punctuation that belongs to the sentence: `.,;:!?'` and a `)` or `]`
/// the URL does not open.
fn trim_url(mut url: &str) -> &str {
    loop {
        let unopened =
            |close: char, open: char| url.ends_with(close) && url.matches(close).count() > url.matches(open).count();
        if url.ends_with(['.', ',', ';', ':', '!', '?', '\'']) || unopened(')', '(') || unopened(']', '[') {
            url = &url[..url.len() - 1];
        } else {
            return url;
        }
    }
}

/// A log line: a level marker (`error:` red, `warning:` yellow, `note:` dim) and the message.
fn log_line(level: Level, message: &str, look: Look) -> String {
    format!("{} {}", level_marker(level, look), look.linkify(message))
}

fn level_marker(level: Level, look: Look) -> String {
    match level {
        Level::Error => look.paint("error:", Style::new().red().bold()),
        Level::Warning => look.paint("warning:", Style::new().yellow().bold()),
        Level::Note => look.paint("note:", crate::theme::muted()),
    }
}

/// A log line for `stream` outside a progress display: `error: …`, `warning: …`, `note: …`.
pub(crate) fn log(level: Level, message: &str, stream: Stream) -> String {
    log_line(level, message, stream.look())
}

/// A plan or result row for `stream`, fitted to its width less `indent` when it is a terminal.
pub(crate) fn row(row: &Row, stream: Stream, indent: usize) -> String {
    render_row(row, stream.look(), stream.width().map(|width| width.saturating_sub(indent)))
}

/// Installs the global `tracing` subscriber for the binary.
///
/// Logs go to **stderr**: the MCP server speaks JSON-RPC over stdout (the rmcp stdio transport),
/// so logs on stdout would corrupt the protocol stream. `filter` is an `EnvFilter` directive (see
/// [`log_filter`]). Each event is written in one piece through [`LogWriter`], which suspends a live
/// progress bar meanwhile. ANSI styling follows the stderr colours (`--color`, `NO_COLOR`).
///
/// Uses `try_init` so a subscriber already installed (e.g. by a test harness) is not clobbered.
fn init_tracing(filter: &str) {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("error"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(stderr_colors())
        .with_writer(LogWriter)
        .event_format(LogFormat)
        .try_init();
}

/// Formats a `tracing` event like every other log line: a level marker, the message and its
/// fields (`warning: the usage log could not be written error=…`).
struct LogFormat;

impl<S, N> tracing_subscriber::fmt::FormatEvent<S, N> for LogFormat
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    N: for<'a> tracing_subscriber::fmt::FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        context: &tracing_subscriber::fmt::FmtContext<'_, S, N>,
        mut writer: tracing_subscriber::fmt::format::Writer<'_>,
        event: &tracing::Event<'_>,
    ) -> std::fmt::Result {
        let look = Look {
            colors: writer.has_ansi_escapes(),
            greys: false,
        };
        let marker = match *event.metadata().level() {
            tracing::Level::ERROR => level_marker(Level::Error, look),
            tracing::Level::WARN => level_marker(Level::Warning, look),
            tracing::Level::INFO => level_marker(Level::Note, look),
            tracing::Level::DEBUG => look.paint("debug:", crate::theme::muted()),
            tracing::Level::TRACE => look.paint("trace:", crate::theme::muted()),
        };
        write!(writer, "{marker} ")?;
        context.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

/// A `tracing` writer that buffers one event and writes it to stderr around the live bar.
struct LogWriter;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogWriter {
    type Writer = LogEvent;

    fn make_writer(&'a self) -> Self::Writer {
        LogEvent(Vec::new())
    }
}

/// One buffered log event, written when dropped.
struct LogEvent(Vec<u8>);

impl Write for LogEvent {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for LogEvent {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let write = || {
            let _ = std::io::stderr().lock().write_all(&self.0);
        };
        let display = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match display {
            Some(display) => display.suspend(write),
            None => write(),
        }
    }
}

/// The configuration an index command runs against: the header of `extract`, `sync`, `rebuild`
/// and `eval`, and the first section of `index status`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ConfigSummary {
    /// The configuration file; absent when the built-in defaults are used.
    pub(crate) file: Option<String>,
    /// `users/<id>` or `groups/<id>`.
    pub(crate) zotero_library: String,
    pub(crate) zotero_local_api: String,
    pub(crate) qdrant_url: String,
    /// `[embeddings.NAME]` by name.
    pub(crate) embeddings: BTreeMap<String, EndpointSummary>,
    /// `[indexes.NAME]` by name.
    pub(crate) indexes: BTreeMap<String, IndexSummary>,
    pub(crate) mineru_url: String,
    pub(crate) mineru_tier: String,
    pub(crate) mineru_concurrency: usize,
    /// The enrichment targets and their chat models, by target; empty while enrichment is off.
    pub(crate) enrichment: BTreeMap<String, ModelSummary>,
    /// The profiles `eval` runs, or every configured one for `status`; empty for the other
    /// commands.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) profiles: Vec<String>,
}

/// The chat model of one enrichment target in the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ModelSummary {
    /// The `[models.NAME]` name.
    pub(crate) name: String,
    pub(crate) model: String,
    pub(crate) url: String,
    pub(crate) concurrency: usize,
}

/// One embedding endpoint of the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct EndpointSummary {
    pub(crate) model: String,
    pub(crate) url: String,
    /// Absent when the model's native size is used.
    pub(crate) dimensions: u32,
    pub(crate) concurrency: usize,
    /// Texts per request (the header only).
    #[serde(skip)]
    pub(crate) batch_size: usize,
}

/// One index of the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct IndexSummary {
    pub(crate) collection: String,
    pub(crate) vectors: Vec<String>,
    /// What each vector is, aligned with `vectors` (the header only): `qwen3, context: title`.
    #[serde(skip)]
    pub(crate) details: Vec<String>,
}

/// A vector as the header describes it: its endpoint or `bm25 (language)`, and what its text is
/// composed of besides the content.
fn describe(vector: &VectorConfig) -> String {
    let kind = match &vector.kind {
        VectorKind::Dense {
            embedding,
        } => safe_text(embedding),
        VectorKind::Bm25(config) => format!("bm25 ({})", config.language),
    };
    let context = |kind: String, context: &[ContextPart]| {
        if context.is_empty() {
            kind
        } else {
            let parts: Vec<&str> = context.iter().map(|part| part.as_str()).collect();
            format!("{kind}, context: {}", parts.join(", "))
        }
    };
    match &vector.composition {
        Composition::Chunk {
            context: parts,
            ..
        } => context(kind, parts),
        Composition::Document {
            fields,
        } => format!("{kind}, document: {}", fields.join(", ")),
        Composition::Element {
            level,
            parts,
            context: lines,
        } => {
            let parts: Vec<&str> = parts.iter().map(|part| part.as_str()).collect();
            context(format!("{kind}, {}: {}", level.as_str(), parts.join(", ")), lines)
        }
        Composition::Image {
            level,
        } => format!("{kind}, {}: image", level.as_str()),
    }
}

/// A URL without user name or password.
fn public_url(url: &Url) -> String {
    let mut url = url.clone();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.to_string()
}

impl ConfigSummary {
    pub(crate) fn new(file: Option<&Path>, config: &ResolvedConfig, profiles: Vec<String>) -> Self {
        let library = config.library_identity();
        let mineru = config.mineru();
        let qdrant = config.qdrant();
        let enrichment = config.enrichment();
        Self {
            file: file.map(|path| path.display().to_string()),
            zotero_library: format!("{}/{}", library.library_type.as_str(), library.library_id),
            zotero_local_api: public_url(&config.zotero_capability_value(None).local_base_url),
            qdrant_url: public_url(&qdrant.url),
            embeddings: config
                .profiles()
                .embeddings
                .iter()
                .map(|(name, endpoint)| {
                    (
                        name.clone(),
                        EndpointSummary {
                            model: endpoint.model.clone(),
                            url: public_url(&endpoint.base_url),
                            dimensions: endpoint.dimensions,
                            concurrency: endpoint.concurrency,
                            batch_size: endpoint.batch_size,
                        },
                    )
                })
                .collect(),
            indexes: config
                .profiles()
                .indexes
                .iter()
                .map(|(name, index)| {
                    (
                        name.clone(),
                        IndexSummary {
                            collection: index.collection.clone(),
                            vectors: index.vectors.clone(),
                            details: index
                                .vectors
                                .iter()
                                .map(|name| config.profiles().vectors.get(name).map(describe).unwrap_or_default())
                                .collect(),
                        },
                    )
                })
                .collect(),
            mineru_url: public_url(&mineru.url),
            mineru_tier: mineru.tier.as_str().to_owned(),
            mineru_concurrency: mineru.concurrency,
            enrichment: enrichment
                .iter()
                .flat_map(|enrichment| &enrichment.targets)
                .map(|(target, config)| {
                    let summary = ModelSummary {
                        name: config.model.name.clone(),
                        model: config.model.model.clone(),
                        url: public_url(&config.model.base_url),
                        concurrency: config.model.concurrency,
                    };
                    (target.as_str().to_owned(), summary)
                })
                .collect(),
            profiles,
        }
    }

    /// What the run's services work on at once, for the live display's estimates.
    pub(crate) fn concurrency(&self) -> Concurrency {
        Concurrency {
            enrich: self
                .enrichment
                .values()
                .map(|model| (&model.name, model.concurrency))
                .collect::<BTreeMap<_, _>>()
                .values()
                .sum::<usize>()
                .max(1),
            embed: self.embeddings.iter().map(|(name, endpoint)| (name.clone(), endpoint.concurrency)).collect(),
            targets: 1,
        }
    }

    /// Label and value rows, in display order. Indexes and embedding endpoints are trees whose
    /// lines follow the label (see [`key_values`]).
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let embeddings: Vec<(String, Vec<(String, String)>)> = self
            .embeddings
            .iter()
            .map(|(name, endpoint)| {
                let dimensions = format!(", {} dimensions", endpoint.dimensions);
                let head = format!(
                    "{name}  {} at {}{dimensions}, batch {}, {} at a time",
                    safe_text(&endpoint.model),
                    endpoint.url,
                    endpoint.batch_size,
                    endpoint.concurrency
                );
                (head, Vec::new())
            })
            .collect();
        let indexes: Vec<(String, Vec<(String, String)>)> = self
            .indexes
            .iter()
            .map(|(name, index)| {
                let vectors = index
                    .vectors
                    .iter()
                    .enumerate()
                    .map(|(at, vector)| (vector.clone(), index.details.get(at).cloned().unwrap_or_default()))
                    .collect();
                (format!("{name} → {}", safe_text(&index.collection)), vectors)
            })
            .collect();
        let enrichment = if self.enrichment.is_empty() {
            "off".to_owned()
        } else {
            let width = self.enrichment.keys().map(|target| target.chars().count()).max().unwrap_or(0);
            tree(
                self.enrichment
                    .iter()
                    .map(|(target, model)| {
                        let head = format!(
                            "{target:<width$}  {} › {} at {}, {} at a time",
                            model.name,
                            safe_text(&model.model),
                            model.url,
                            model.concurrency
                        );
                        (head, Vec::new())
                    })
                    .collect(),
            )
        };
        let mut rows = vec![
            ("configuration", self.file.as_deref().map_or_else(|| "built-in defaults (no file)".to_owned(), safe_text)),
            ("zotero", format!("library {}, local API {}", self.zotero_library, self.zotero_local_api)),
            ("qdrant", self.qdrant_url.clone()),
            ("indexes", tree(indexes)),
            ("embeddings", tree(embeddings)),
            (
                "mineru",
                format!("{}, tier {}, {} at a time", self.mineru_url, self.mineru_tier, self.mineru_concurrency),
            ),
            ("enrichment", enrichment),
        ];
        if !self.profiles.is_empty() {
            rows.push(("profiles", self.profiles.join(", ")));
        }
        rows
    }

    /// The header block: a title line, then the configuration rows, each line cut to the
    /// terminal's width when stderr is a terminal. It goes to stderr, ahead of the progress
    /// display.
    pub(crate) fn header(&self, heading: &str) -> String {
        let width = stderr_is_terminal().then(|| terminal_size().1);
        self.header_within(heading, width)
    }

    fn header_within(&self, heading: &str, width: Option<usize>) -> String {
        let mut out = format!("{}\n", title(heading, Stream::Stderr));
        out.push_str(&key_values(&self.rows(), Stream::Stderr));
        match width {
            Some(width) => out.lines().map(|line| format!("{}\n", console::truncate_str(line, width, "…"))).collect(),
            None => out,
        }
    }
}

/// Branches as a tree value for [`key_values`]: each branch's head on its own line, then its
/// leaves with their names aligned; `not configured` without branches.
fn tree(branches: Vec<(String, Vec<(String, String)>)>) -> String {
    if branches.is_empty() {
        return "not configured".to_owned();
    }
    let mut out = String::new();
    let last_branch = branches.len() - 1;
    for (at, (head, leaves)) in branches.into_iter().enumerate() {
        let (joint, stem) = if at == last_branch {
            ("└─", "   ")
        } else {
            ("├─", "│  ")
        };
        let _ = write!(out, "\n{joint} {head}");
        let width = leaves.iter().map(|(name, _)| name.chars().count()).max().unwrap_or(0);
        let last_leaf = leaves.len().saturating_sub(1);
        for (at, (name, value)) in leaves.into_iter().enumerate() {
            let joint = if at == last_leaf {
                "└─"
            } else {
                "├─"
            };
            let _ = write!(out, "\n{stem}{joint} {}", format!("{name:<width$}  {value}").trim_end());
        }
    }
    out
}

/// Renders `label  value` rows with the values aligned, each line indented by two spaces; labels
/// are dimmed on a colour terminal. A value's further lines follow under the label, indented like
/// it: a value starting with a line break (a tree) starts on the line after the label.
pub(crate) fn key_values(rows: &[(&str, String)], stream: Stream) -> String {
    let width = rows.iter().map(|(label, _)| label.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (label, value) in rows {
        let value = stream.look().linkify(value);
        let mut lines = value.split('\n');
        match lines.next() {
            Some(first) if !first.is_empty() => {
                let label = stream.style(crate::theme::muted(), format!("{label:<width$}"));
                let _ = writeln!(out, "  {label}  {first}");
            }
            _ => {
                let _ = writeln!(out, "  {}", stream.style(crate::theme::muted(), label));
            }
        }
        for line in lines {
            let _ = writeln!(out, "  {line}");
        }
    }
    out
}

/// A two-column summary table (`label`, count) followed by the total time.
pub(crate) fn summary_table(rows: &[(&str, usize)], elapsed: Duration) -> String {
    let mut table = Table::new();
    table.load_style(UTF8_FULL_CONDENSED.with_rounded_corners());
    for (label, count) in rows {
        table.add_row(vec![(*label).to_owned(), crate::format::count(*count as u64)]);
    }
    table.add_row(vec!["total time".to_owned(), crate::format::duration(elapsed)]);
    if let Some(column) = table.column_mut(1) {
        column.set_cell_alignment(CellAlignment::Right);
    }
    table.to_string()
}

/// What a live display counts besides the pipeline stages: the services' concurrency, the prices
/// of model requests, and how targets without stages are named.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Work {
    pub(crate) concurrency: Concurrency,
    pub(crate) prices: PriceBook,
    /// The bar label and the unit of targets without stages: `search` and `queries`.
    pub(crate) label: &'static str,
    pub(crate) unit: &'static str,
}

impl Work {
    pub(crate) fn new(concurrency: Concurrency) -> Self {
        Self {
            concurrency,
            prices: PriceBook::default(),
            label: "targets",
            unit: "targets",
        }
    }

    /// Prices the stages' model requests for their cost column.
    pub(crate) fn priced(self, prices: PriceBook) -> Self {
        Self {
            prices,
            ..self
        }
    }

    /// Names targets without stages: their bar's `label` and `unit`.
    pub(crate) fn targets(self, label: &'static str, unit: &'static str) -> Self {
        Self {
            label,
            unit,
            ..self
        }
    }
}

impl Default for Work {
    fn default() -> Self {
        Self::new(Concurrency::default())
    }
}

/// Renders [`Progress`] events: a spinner, bars and item lines on terminals, plain lines
/// otherwise.
///
/// On a terminal, a spinner names the planning step until the run is planned; then a bar per
/// working stage (extracted pages, enrichment requests, embedded chunks, or the targets themselves
/// when they have no stages) with its time left, an overall row with the share of the estimated
/// total time, the elapsed time and the time left, and a line per item in flight. A run of one
/// target shows only its line and the elapsed time. Result lines are printed above. Off a terminal
/// only the result lines and notes are written.
pub(crate) struct Reporter {
    /// Where result lines and notes go.
    lines: Lines,
    /// The live display on stderr, while one is shown; shared with its ticker thread.
    live: Arc<Mutex<Option<Live>>>,
    /// `--quiet` on stderr lines: only failed rows, warnings and errors are written.
    quiet: bool,
}

/// Where a [`Reporter`] writes result lines.
enum Lines {
    /// Above the live display.
    Live,
    /// To a writer, styled with `look` and fitted to `width` when it is a terminal.
    Plain {
        writer: Mutex<Box<dyn Write + Send>>,
        look: Look,
        width: Option<usize>,
    },
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Reporter {
    /// A live display when stderr is a terminal, plain stderr lines otherwise.
    pub(crate) fn stderr(work: Work) -> Self {
        if stderr_is_terminal() {
            Self::live(Lines::Live, work)
        } else {
            Self {
                lines: Lines::Plain {
                    writer: Mutex::new(Box::new(std::io::stderr())),
                    look: Stream::Stderr.look(),
                    width: None,
                },
                live: Arc::default(),
                quiet: quiet(),
            }
        }
    }

    /// Plain lines on stdout (dry runs, whose plan is the command's output), with the planning
    /// spinner on stderr when it is a terminal. The spinner is cleared before the first line.
    pub(crate) fn stdout() -> Self {
        Self::stdout_with(Work::default())
    }

    /// Plain lines on stdout like [`Reporter::stdout`], with a live display of `work` on stderr
    /// when it is a terminal (the `item` commands' lookups).
    pub(crate) fn stdout_with(work: Work) -> Self {
        let lines = Lines::Plain {
            writer: Mutex::new(Box::new(std::io::stdout())),
            look: Stream::Stdout.look(),
            width: Stream::Stdout.width(),
        };
        if stderr_is_terminal() {
            Self::live(lines, work)
        } else {
            Self {
                lines,
                live: Arc::default(),
                quiet: false,
            }
        }
    }

    fn live(lines: Lines, work: Work) -> Self {
        let live = Arc::new(Mutex::new(Some(Live::new(work, Look::stderr()))));
        spawn_ticker(Arc::downgrade(&live));
        Self {
            lines,
            live,
            quiet: false,
        }
    }

    #[cfg(test)]
    fn plain(writer: Box<dyn Write + Send>, quiet: bool) -> Self {
        Self {
            lines: Lines::Plain {
                writer: Mutex::new(writer),
                look: Look::PLAIN,
                width: None,
            },
            live: Arc::default(),
            quiet,
        }
    }

    /// Whether the live bars are drawn (and the summary should be a table).
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.lines, Lines::Live)
    }

    /// Removes the display; plain output is unaffected. Idempotent.
    pub(crate) fn finish(&self) {
        if let Some(live) = lock(&self.live).take() {
            live.clear();
        }
    }

    /// Runs `write` (which prints to stdout or stderr) with the display hidden.
    pub(crate) fn suspend<R>(&self, write: impl FnOnce() -> R) -> R {
        let multi = lock(&self.live).as_ref().map(|live| live.multi.clone());
        match multi {
            Some(multi) => multi.suspend(write),
            None => write(),
        }
    }

    /// Sets the planning spinner's text (what the command is doing). Once every planned target
    /// has finished, the spinner replaces the bars again.
    pub(crate) fn message(&self, text: &str) {
        self.update(|live, _| live.step(text));
    }

    /// Applies `update` to the live display, if any, and redraws it unless it was just redrawn.
    fn update(&self, update: impl FnOnce(&mut Live, Instant)) {
        if let Some(live) = lock(&self.live).as_mut() {
            let now = Instant::now();
            update(live, now);
            if live.drawn.is_none_or(|drawn| now.saturating_duration_since(drawn) >= EVENT_REDRAW) {
                live.redraw(now);
            }
        }
    }

    /// Writes the line `render` makes for a look and a width: above the live display, so that it
    /// starts on its own line, or as a plain line.
    fn write_line(&self, render: impl Fn(Look, Option<usize>) -> String) {
        match &self.lines {
            Lines::Live => match lock(&self.live).as_ref() {
                Some(live) => {
                    let width = live.size.map_or_else(|| terminal_size().1, |(_, columns)| columns);
                    let _ = live.multi.println(render(live.look, Some(width)));
                }
                None => eprintln!("{}", render(Stream::Stderr.look(), Stream::Stderr.width())),
            },
            Lines::Plain {
                writer,
                look,
                width,
            } => {
                // Plain lines replace the live display for good.
                self.finish();
                let mut writer = lock(writer);
                let _ = writeln!(writer, "{}", render(*look, *width));
                let _ = writer.flush();
            }
        }
    }
}

/// Redraws the display at the pace it asks for, until it is finished or dropped.
fn spawn_ticker(display: Weak<Mutex<Option<Live>>>) {
    let ticker = move || {
        loop {
            let Some(display) = display.upgrade() else {
                return;
            };
            let pause = match lock(&display).as_mut() {
                Some(live) => live.tick(Instant::now()),
                None => return,
            };
            drop(display);
            std::thread::sleep(pause);
        }
    };
    // Without the thread the display still redraws on events.
    let _ = std::thread::Builder::new().name("laboro-progress".to_owned()).spawn(ticker);
}

/// The terminal's rows and columns.
fn terminal_size() -> (usize, usize) {
    let (rows, columns) = console::Term::stderr().size();
    (usize::from(rows), usize::from(columns))
}

/// How lines are styled: colours (off with `NO_COLOR` or off a terminal) and the 256-colour greys
/// a finished line fades through, towards the terminal's background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    colors: bool,
    greys: bool,
}

impl Look {
    pub(crate) const PLAIN: Self = Self {
        colors: false,
        greys: false,
    };

    /// Colours without greys, for tests of styled output.
    #[cfg(test)]
    pub(crate) const COLOURS: Self = Self {
        colors: true,
        greys: false,
    };

    /// `text` with each `http(s)://` and `zotero://` URL in it as a terminal hyperlink (OSC 8),
    /// shown as itself, when the look is styled; trailing punctuation stays outside the link.
    /// Text that already holds a hyperlink is returned unchanged.
    pub(crate) fn linkify(self, text: &str) -> String {
        if !self.colors || text.contains(OSC8) {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = LINK_SCHEMES.iter().filter_map(|scheme| rest.find(scheme)).min() {
            let (before, from) = rest.split_at(start);
            out.push_str(before);
            let end = from.find(|c: char| c.is_whitespace() || c.is_control() || "\"<>`".contains(c));
            let url = trim_url(&from[..end.unwrap_or(from.len())]);
            if LINK_SCHEMES.iter().any(|scheme| url.len() > scheme.len() && url.starts_with(scheme)) {
                out.push_str(&format!("{OSC8};{url}\x1b\\{url}{OSC8};\x1b\\"));
            } else {
                out.push_str(url);
            }
            rest = &from[url.len()..];
        }
        out.push_str(rest);
        out
    }

    fn stderr() -> Self {
        let colors = stderr_colors();
        Self {
            colors,
            greys: colors && crate::theme::greys(),
        }
    }

    pub(crate) fn paint(self, text: &str, style: Style) -> String {
        if self.colors {
            style.force_styling(true).apply_to(text).to_string()
        } else {
            text.to_owned()
        }
    }
}

const fn lane_colour(lane: Lane) -> Color {
    match lane {
        Lane::Extract => Color::Blue,
        Lane::Enrich => Color::Magenta,
        Lane::Embed => Color::Cyan,
    }
}

/// Bar width in characters, between the brackets.
const BAR_WIDTH: usize = 24;
/// One period of the wave drawn while a time is not known.
const WAVE: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▄', '▃', '▂'];
const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// Characters a title keeps however narrow the terminal.
const MIN_TITLE: usize = 12;

/// `[=========>      ]` for `share` of the work done.
fn bar(share: f64, colour: Color, look: Look) -> String {
    let filled = ((share.clamp(0.0, 1.0) * BAR_WIDTH as f64).floor() as usize).min(BAR_WIDTH);
    let mut inner = "=".repeat(filled);
    if filled < BAR_WIDTH {
        inner.push('>');
        inner.push_str(&" ".repeat(BAR_WIDTH - filled - 1));
    }
    format!("[{}]", look.paint(&inner, Style::new().fg(colour)))
}

/// A wave moving right with `phase`, for a bar whose time is not known yet.
fn wave(phase: usize, colour: Color, look: Look) -> String {
    let inner: String = (0..BAR_WIDTH).map(|at| WAVE[(at + WAVE.len() - phase % WAVE.len()) % WAVE.len()]).collect();
    format!("[{}]", look.paint(&inner, Style::new().fg(colour).dim()))
}

/// A stage's time left, once it has completed a unit and its time is known.
fn known_left(stage: &StageView) -> Option<Duration> {
    stage.left.filter(|_| stage.measured && stage.total > 0)
}

/// A stage's label, bar and counts: `extract [====>   ]  120/400 pages   `; a wave until its time
/// is known.
fn stage_head(stage: &StageView, work: &Work, phase: usize, look: Look) -> String {
    let (label, unit, colour) = match stage.track {
        Track::Lane(lane) => (lane.label(), lane.unit(), lane_colour(lane)),
        Track::Targets => (work.label, work.unit, Color::Cyan),
    };
    // An estimated total reads `20/≈1.8K`; the padding counts what the terminal shows.
    let (done, total) = (count(stage.done), count(stage.total));
    let approx = if stage.estimated {
        look.paint("≈", crate::theme::muted())
    } else {
        String::new()
    };
    let width = done.chars().count() + 1 + usize::from(stage.estimated) + total.chars().count();
    let counts = format!("{:pad$}{done}/{approx}{total}", "", pad = 11usize.saturating_sub(width));
    let shown = match known_left(stage) {
        Some(_) => bar(stage.done as f64 / stage.total as f64, colour, look),
        None => wave(phase, colour, look),
    };
    let rate = stage.rate.map(throughput).unwrap_or_default();
    let spend = stage.spend.map_or_else(|| " ".repeat(COST_WIDTH), |spend| spent(spend, look));
    let (mark, label) = match stage.activity {
        Activity::Working => {
            (look.paint(&SPINNER[phase % SPINNER.len()].to_string(), Style::new().fg(colour)), format!("{label:>7}"))
        }
        Activity::Waiting => {
            (look.paint("·", crate::theme::muted()), look.paint(&format!("{label:>7}"), crate::theme::muted()))
        }
        Activity::Done => (look.paint("✓", Style::new().green()), format!("{label:>7}")),
    };
    format!("{mark} {label} {shown} {counts} {unit:<8} {rate:>8} {spend}")
}

/// A stage's cost so far, padded to a column: `$0.013`; `≥ $0.013` when some requests had no
/// price, `unpriced` when none had one.
fn spent(spend: Spend, look: Look) -> String {
    let text = match (spend.priced, spend.unpriced) {
        (priced, false) => crate::format::usd(Some(priced)),
        (0.0, true) => "unpriced".to_owned(),
        (priced, true) => format!("{} {}", look.paint("≥", crate::theme::muted()), crate::format::usd(Some(priced))),
    };
    let width = console::measure_text_width(&text);
    format!("{:pad$}{text}", "", pad = COST_WIDTH.saturating_sub(width))
}

/// The width of the cost column: `≥ $0.0013`.
const COST_WIDTH: usize = 9;

/// An average rate in units per second, per minute or per hour, whichever reads above one:
/// `12.3/s`, `6.5/min`, `2.2/h`.
fn throughput(per_second: f64) -> String {
    let (value, per) = match per_second {
        rate if rate >= 1.0 => (rate, "s"),
        rate if rate * 60.0 >= 1.0 => (rate * 60.0, "min"),
        rate => (rate * 3600.0, "h"),
    };
    format!("{}/{per}", crate::format::rate(value))
}

/// One stage bar: `extract [====>   ]  120/400 pages     ≈ 4m 05s left`; a wave and no time left
/// until the stage has completed a unit and its time is known; `took 4m 05s` once it is done.
fn stage_row(stage: &StageView, work: &Work, phase: usize, look: Look) -> String {
    let left = known_left(stage).filter(|_| stage.done < stage.total);
    let time = match (stage.took, left) {
        (Some(took), _) => format!("  took {}", duration(took)),
        (None, Some(left)) => format!("  {} left", approx_in(&duration(left), look)),
        (None, None) => String::new(),
    };
    format!("{}{time}", stage_head(stage, work, phase, look)).trim_end().to_owned()
}

/// The row of a run with one stage: its bar and counts, then the elapsed time and the time left
/// (`extract [===>    ]  120/400 pages  1m 12s elapsed, ≈ 4m 05s left`), or a wave and no estimate
/// while the time left is unknown.
fn single_stage_row(stage: &StageView, view: &View, work: &Work, phase: usize, look: Look) -> String {
    let stage = StageView {
        left: view.left,
        ..*stage
    };
    let elapsed = duration(view.elapsed);
    let time = match known_left(&stage) {
        Some(left) => format!("{elapsed} elapsed, {} left", approx_in(&duration(left), look)),
        None => format!("{elapsed} elapsed, no estimate yet"),
    };
    format!("{}  {time}", stage_head(&stage, work, phase, look).trim_end())
}

/// The overall row: `overall [===>    ]  23.4%  1m 12s elapsed, ≈ 4m 05s left`, or a wave and no
/// estimate while the time left is unknown.
fn overall_row(view: &View, phase: usize, look: Look) -> String {
    let elapsed = duration(view.elapsed);
    match (view.share, view.left) {
        (Some(share), Some(left)) => format!(
            "{:>9} {} {:>6}  {elapsed} elapsed, {} left",
            "overall",
            bar(share, Color::Green, look),
            crate::format::percent(share),
            approx_in(&duration(left), look)
        ),
        _ => format!("{:>9} {}  {elapsed} elapsed, no estimate yet", "overall", wave(phase, Color::Green, look)),
    }
}

/// A target's stages: `extracted ✓, enriching 10/30, embedding 5/100`, then the step between
/// stages it is on (`chunking`).
fn stage_text(target: &Target, look: Look) -> String {
    let mut parts: Vec<String> = target
        .stages()
        .into_iter()
        .map(|(lane, state)| {
            let colour = Style::new().fg(lane_colour(lane));
            let (doing, done) = match lane {
                Lane::Extract => ("extracting", "extracted"),
                Lane::Enrich => ("enriching", "enriched"),
                Lane::Embed => ("embedding", "embedded"),
            };
            match state {
                StageState::Extracting(ExtractPhase::Queued) => look.paint("queued", crate::theme::muted()),
                StageState::Extracting(phase) => {
                    let doing = match phase {
                        ExtractPhase::Uploading => "uploading",
                        ExtractPhase::Downloading => "downloading",
                        ExtractPhase::Queued | ExtractPhase::Parsing => doing,
                    };
                    look.paint(doing, colour)
                }
                StageState::Working {
                    done,
                    total,
                } => format!("{} {}/{}", look.paint(doing, colour), count(done), count(total)),
                StageState::Done => {
                    format!("{} {}", look.paint(done, colour), look.paint("✓", Style::new().green()))
                }
            }
        })
        .collect();
    if target.finished.is_none() {
        let step = match target.step() {
            Some(Stage::Read) => Some("reading"),
            Some(Stage::Chunk) => Some("chunking"),
            Some(Stage::Write) => Some("writing"),
            _ => None,
        };
        parts.extend(step.map(str::to_owned));
    }
    parts.join(", ")
}

/// One item line: a spinner (✓ or ✗ once finished), the clock since the item was queued, its
/// title in italics cut to fit `width`, its pages and its stages.
fn item_line(target: &Target, now: Instant, frame: usize, width: usize, look: Look) -> String {
    let since = target.started.unwrap_or(now);
    let (end, mark) = match target.finished {
        Some((at, true)) => (at, look.paint("✓", Style::new().green())),
        Some((at, false)) => (at, look.paint("✗", Style::new().red())),
        None => (now, look.paint(&SPINNER[frame % SPINNER.len()].to_string(), Style::new().green())),
    };
    let clock = duration(end.saturating_duration_since(since));
    let pages = if target.is_document() {
        let pages = format!("{} p", count(u64::from(target.pages)));
        if target.estimated {
            format!("  {}", approx_in(&pages, look))
        } else {
            format!("  {pages}")
        }
    } else {
        String::new()
    };
    let stages = stage_text(target, look);
    let stages = if stages.is_empty() {
        stages
    } else {
        format!("  {stages}")
    };
    let fixed = 2 + 6 + 2 + console::measure_text_width(&pages) + console::measure_text_width(&stages);
    let room = width.saturating_sub(fixed).max(MIN_TITLE);
    let title = console::truncate_str(&target.label, room, "…");
    let title = look.paint(&title, Style::new().italic());
    let line = format!("{mark} {clock:>6}  {title}{pages}{stages}");
    console::truncate_str(&line, width, "…").into_owned()
}

/// A finished line's age: `None` while it shows as it is, the fade's progress (0 to 1) while it
/// fades, and `Some(1.0)` once it is to be removed.
fn fading(target: &Target, now: Instant) -> Option<f64> {
    let (at, _) = target.finished?;
    let age = now.saturating_duration_since(at).checked_sub(HOLD)?;
    Some((age.as_secs_f64() / FADE.as_secs_f64()).min(1.0))
}

/// What the display shows at one moment, and when to redraw it.
#[derive(Debug, Default)]
struct Frame {
    /// The stage bars and the overall row.
    rows: Vec<String>,
    /// The item lines.
    items: Vec<String>,
}

/// The terminal display: the planning spinner, then the rows and item lines and the [`Meter`]
/// behind them.
struct Live {
    multi: MultiProgress,
    look: Look,
    work: Work,
    /// The terminal's rows and columns; fixed for tests.
    size: Option<(usize, usize)>,
    spinner: Option<ProgressBar>,
    /// The stage bars and the overall row, top to bottom.
    rows: Vec<ProgressBar>,
    /// The item lines below them.
    items: Vec<ProgressBar>,
    meter: Meter,
    /// The run has one target: only its line and the elapsed time are shown.
    single: bool,
    /// Ticks so far: the spinners' frame.
    frame: usize,
    /// The last redraw.
    drawn: Option<Instant>,
}

/// A bar showing one line of text, drawn once it is added to the display.
fn line_bar() -> ProgressBar {
    let bar = ProgressBar::with_draw_target(None, ProgressDrawTarget::hidden());
    bar.set_style(ProgressStyle::with_template("{msg}").unwrap_or_else(|_| ProgressStyle::default_bar()));
    bar
}

/// The planning spinner: the step and the time it has taken so far.
fn planning_spinner(look: Look) -> ProgressBar {
    let template = if look.colors {
        "{spinner:.green} {clock} {wide_msg}"
    } else {
        "{spinner} {clock} {wide_msg}"
    };
    let style = ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_spinner()).with_key(
        "clock",
        |state: &ProgressState, out: &mut dyn std::fmt::Write| {
            let _ = out.write_str(&duration(state.elapsed()));
        },
    );
    let spinner = ProgressBar::with_draw_target(None, ProgressDrawTarget::hidden());
    spinner.set_style(style);
    spinner.set_message("starting");
    spinner
}

/// Shows `lines` on `bars`, which start at `offset` in the display: adds bars or removes the
/// extra ones from the end.
fn show(multi: &MultiProgress, bars: &mut Vec<ProgressBar>, lines: Vec<String>, offset: usize) {
    while bars.len() > lines.len() {
        if let Some(bar) = bars.pop() {
            bar.finish_and_clear();
            multi.remove(&bar);
        }
    }
    while bars.len() < lines.len() {
        let bar = multi.insert(offset + bars.len(), line_bar());
        bars.push(bar);
    }
    for (bar, line) in bars.iter().zip(lines) {
        bar.set_message(line);
    }
}

impl Live {
    /// The display on stderr, registered so that log lines suspend it.
    fn new(work: Work, look: Look) -> Self {
        let live = Self::with_target(ProgressDrawTarget::stderr(), work, look, None);
        *lock(&ACTIVE) = Some(live.multi.clone());
        live
    }

    fn with_target(target: ProgressDrawTarget, work: Work, look: Look, size: Option<(usize, usize)>) -> Self {
        let multi = MultiProgress::with_draw_target(target);
        let spinner = multi.add(planning_spinner(look));
        let meter = Meter::new(work.concurrency.clone());
        Self {
            multi,
            look,
            work,
            size,
            spinner: Some(spinner),
            rows: Vec::new(),
            items: Vec::new(),
            meter,
            single: false,
            frame: 0,
            drawn: None,
        }
    }

    fn clear(mut self) {
        self.drop_bars();
        let _ = self.multi.clear();
        *lock(&ACTIVE) = None;
    }

    /// Removes the spinner, rows and item lines.
    fn drop_bars(&mut self) {
        let bars = self.spinner.take().into_iter().chain(self.rows.drain(..)).chain(self.items.drain(..));
        for bar in bars {
            bar.finish_and_clear();
            self.multi.remove(&bar);
        }
    }

    /// A planning step: shown by the spinner, which returns once every planned target finished.
    fn step(&mut self, text: &str) {
        if self.spinner.is_none() && self.meter.planned_count() > 0 && self.meter.all_finished() {
            self.drop_bars();
            self.meter = Meter::new(self.work.concurrency.clone());
            self.spinner = Some(self.multi.add(planning_spinner(self.look)));
        }
        if let Some(spinner) = &self.spinner {
            spinner.set_message(text.to_owned());
        }
    }

    fn planned(&mut self, targets: &[TargetWeight], now: Instant) {
        if let Some(spinner) = self.spinner.take() {
            spinner.finish_and_clear();
            self.multi.remove(&spinner);
        }
        self.meter.planned(targets, now);
        self.single = self.meter.planned_count() == 1;
        self.redraw(now);
    }

    /// The ticker's redraw: advances the spinners; returns when to tick again.
    fn tick(&mut self, now: Instant) -> Duration {
        self.frame += 1;
        if let Some(spinner) = &self.spinner {
            spinner.tick();
            return FAST;
        }
        self.redraw(now)
    }

    /// Draws the display at `now`; returns when it next needs a redraw.
    fn redraw(&mut self, now: Instant) -> Duration {
        self.drawn = Some(now);
        if self.spinner.is_some() {
            return FAST;
        }
        let (height, width) = self.size.unwrap_or_else(terminal_size);
        let frame = self.frame_at(now, height, width);
        show(&self.multi, &mut self.rows, frame.rows, 0);
        show(&self.multi, &mut self.items, frame.items, self.rows.len());
        FAST
    }

    /// The lines at `now` for a terminal of `height` rows and `width` columns.
    fn frame_at(&mut self, now: Instant, height: usize, width: usize) -> Frame {
        if self.meter.planned_count() == 0 {
            return Frame::default();
        }
        let view = self.meter.view(now);
        let phase = (view.elapsed.as_millis() / FAST.as_millis()) as usize;
        let mut rows = Vec::new();
        if self.single {
            rows.push(format!("{:>7} {}", "elapsed", duration(view.elapsed)));
        } else if let [stage] = view.stages.as_slice() {
            rows.push(single_stage_row(stage, &view, &self.work, phase, self.look));
        } else {
            for stage in &view.stages {
                rows.push(stage_row(stage, &self.work, phase, self.look));
            }
            rows.push(overall_row(&view, phase, self.look));
        }
        let rows: Vec<String> =
            rows.into_iter().map(|row| console::truncate_str(&row, width, "…").into_owned()).collect();
        // One spare line for the cursor; at least one line for the items.
        let room = height.saturating_sub(rows.len() + 1).max(1);
        let items = self.item_lines(now, room, width);
        Frame {
            rows,
            items,
        }
    }

    /// The lines of the items in flight and of those still fading, in the order they started;
    /// `+N more` when they need more than `room` lines.
    fn item_lines(&self, now: Instant, room: usize, width: usize) -> Vec<String> {
        let shown: Vec<&Target> =
            self.meter.started_targets().filter(|target| fading(target, now).is_none_or(|fade| fade < 1.0)).collect();
        let visible = if shown.len() > room {
            room - 1
        } else {
            shown.len()
        };
        let mut lines: Vec<String> = shown[..visible]
            .iter()
            .map(|target| match fading(target, now) {
                None => item_line(target, now, self.frame, width, self.look),
                Some(fade) => {
                    let line = item_line(target, now, self.frame, width, Look::PLAIN);
                    if self.look.greys {
                        let grey = crate::theme::fading_grey(fade);
                        self.look.paint(&line, Style::new().color256(grey))
                    } else {
                        self.look.paint(&line, crate::theme::muted())
                    }
                }
            })
            .collect();
        if shown.len() > visible {
            let more = format!("  +{} more", count((shown.len() - visible) as u64));
            lines.push(self.look.paint(&more, crate::theme::muted()));
        }
        lines
    }
}

impl Progress for Reporter {
    fn step(&self, step: Step) {
        self.message(&step.to_string());
    }

    fn planned(&self, targets: &[TargetWeight]) {
        self.update(|live, now| live.planned(targets, now));
    }

    fn started(&self, id: TargetId, label: &str) {
        self.update(|live, now| live.meter.started(id, safe_text(label), now));
    }

    fn stage(&self, id: TargetId, stage: Stage) {
        self.update(|live, _| live.meter.stage(id, stage));
    }

    fn mineru(&self, id: TargetId, event: MineruEvent) {
        self.update(|live, now| live.meter.mineru(id, event, now));
    }

    fn pages(&self, id: TargetId, pages: u32) {
        self.update(|live, _| live.meter.pages(id, pages));
    }

    fn queued(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live, _| live.meter.queued(id, lane, units));
    }

    fn embedding(&self, id: TargetId, name: &str) {
        self.update(|live, _| live.meter.embedding(id, name));
    }

    fn working(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live, now| live.meter.working(id, lane, units, now));
    }

    fn advance(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live, now| live.meter.advance(id, lane, units, now));
    }

    fn reused(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live, _| live.meter.reused(id, lane, units));
    }

    fn spent(&self, key: &Key, tally: &Tally) {
        self.update(|live, _| {
            let cost = live.work.prices.cost(key, tally);
            live.meter.spent(key.kind, cost);
        });
    }

    fn finished(&self, id: TargetId, ok: bool, row: Option<&Row>) {
        if let Some(row) = row {
            self.row(row);
        }
        self.update(|live, now| live.meter.finished(id, ok, now));
    }

    fn row(&self, row: &Row) {
        if !self.quiet || row.change == Change::Fail {
            self.write_line(|look, width| render_row(row, look, width));
        }
    }

    fn log(&self, level: Level, message: &str) {
        if !self.quiet || level != Level::Note {
            self.write_line(|look, _| log_line(level, message, look));
        }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::usage::Kind;

    /// A writer the test can read back.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("buffer").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn weight(id: TargetId, pages: u32, extract: bool, enrich: bool) -> TargetWeight {
        TargetWeight {
            id,
            pages,
            estimated: false,
            bytes: None,
            extract,
            enrich,
            embed: true,
        }
    }

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn millis(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// A display drawn nowhere, 40 rows by 100 columns.
    fn hidden(look: Look, work: Work) -> Live {
        Live::with_target(ProgressDrawTarget::hidden(), work, look, Some((40, 100)))
    }

    #[test]
    fn plain_output_is_one_line_per_result_without_control_sequences() {
        let buffer = Shared::default();
        let reporter = Reporter::plain(Box::new(buffer.clone()), false);
        assert!(!reporter.is_live());
        reporter.step(Step::ListingLibrary);
        reporter.planned(&[weight(0, 12, true, false), weight(1, 3, false, false)]);
        reporter.row(&Row {
            change: Change::Same,
            head: "skip".into(),
            title: None,
            tail: "[SKIP0001]".into(),
        });
        reporter.log(Level::Warning, "main: deletion skipped");
        reporter.started(0, "Paper [ABCD2345]");
        reporter.stage(0, Stage::Extract);
        reporter.advance(0, Lane::Extract, 12);
        reporter.stage(0, Stage::Enrich);
        reporter.queued(0, Lane::Enrich, 4);
        reporter.working(0, Lane::Enrich, 1);
        reporter.reused(0, Lane::Enrich, 1);
        reporter.finished(0, true, Some(&paper_row()));
        reporter.started(1, "query 1: text");
        reporter.finished(1, true, None);
        reporter.finish();
        let output = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf-8");
        assert_eq!(
            output,
            "= skip [SKIP0001]\n\
             warning: main: deletion skipped\n\
             + Paper [ABCD2345] main: index 12 points (1.5s)\n"
        );
        assert!(!output.contains('\u{1b}') && !output.contains('\r'), "no control sequences");
    }

    #[test]
    fn quiet_output_keeps_only_failures_warnings_and_errors() {
        let buffer = Shared::default();
        let reporter = Reporter::plain(Box::new(buffer.clone()), true);
        reporter.log(Level::Note, "listing the library");
        reporter.row(&Row {
            change: Change::Same,
            head: "skip".into(),
            title: None,
            tail: "[SKIP0001]".into(),
        });
        reporter.finished(0, true, Some(&paper_row()));
        reporter.finished(
            1,
            false,
            Some(&Row {
                change: Change::Fail,
                head: "fail".into(),
                title: Some("Broken".into()),
                tail: "[FAIL0001]".into(),
            }),
        );
        reporter.log(Level::Warning, "main: deletion skipped");
        reporter.log(Level::Error, "MinerU stopped answering");
        let output = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf-8");
        assert_eq!(
            output,
            "! fail Broken [FAIL0001]\n\
             warning: main: deletion skipped\n\
             error: MinerU stopped answering\n"
        );
    }

    #[test]
    fn rust_log_decides_alone_and_verbosity_raises_only_laboro() {
        assert_eq!(log_filter(Some("hyper=debug"), 3), "hyper=debug");
        assert_eq!(log_filter(Some("  "), 0), "error");
        assert_eq!(log_filter(None, 0), "error");
        assert_eq!(log_filter(None, 2), "warn,laboro=info");
        assert_eq!(log_filter(None, 9), "warn,laboro=trace");
    }

    fn paper_row() -> Row {
        Row {
            change: Change::Add,
            head: String::new(),
            title: Some("Paper".into()),
            tail: "[ABCD2345] main: index 12 points (1.5s)".into(),
        }
    }

    const COLOURS: Look = Look::COLOURS;

    /// `url` as the OSC 8 hyperlink [`Look::linkify`] writes.
    fn linked(url: &str) -> String {
        format!("\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\")
    }

    #[test]
    fn urls_become_hyperlinks_on_a_styled_terminal_only() {
        let text = "see https://doi.org/10.1/x(2), then zotero://select/library/items/ABCD2345. Not laboro://a.";
        assert_eq!(Look::PLAIN.linkify(text), text);
        let linked_text = COLOURS.linkify(text);
        assert_eq!(
            linked_text,
            format!(
                "see {}, then {}. Not laboro://a.",
                linked("https://doi.org/10.1/x(2)"),
                linked("zotero://select/library/items/ABCD2345")
            )
        );
        assert_eq!(COLOURS.linkify(&linked_text), linked_text, "a linked text is not linked again");
        assert_eq!(COLOURS.linkify("(at http://localhost:6334)"), format!("(at {})", linked("http://localhost:6334")));
        assert_eq!(COLOURS.linkify("bare https:// scheme"), "bare https:// scheme");
        assert_eq!(console::measure_text_width(&linked_text), console::measure_text_width(text));
    }

    #[test]
    fn a_shortened_row_keeps_its_links_whole_url() {
        let row = Row {
            change: Change::Add,
            head: "pdf".into(),
            title: Some("https://example.org/a/very/long/path/to/the/paper.pdf".into()),
            tail: String::new(),
        };
        let shown = render_row(&row, COLOURS, Some(30));
        assert!(shown.contains("\x1b]8;;https://example.org/a/very/long/path/to/the/paper.pdf\x1b\\"), "{shown:?}");
        assert!(console::measure_text_width(&shown) <= 30, "{shown:?}");
    }

    #[test]
    fn a_plan_row_colours_its_symbol_only_with_colours() {
        let row = Row {
            change: Change::Modify,
            head: "reindex         main        ".into(),
            title: Some("A Paper".into()),
            tail: "[ABCD2345]".into(),
        };
        let plain = render_row(&row, Look::PLAIN, None);
        assert_eq!(plain, "~ reindex         main         A Paper [ABCD2345]");
        let coloured = render_row(&row, COLOURS, None);
        assert_ne!(coloured, plain);
        assert_eq!(console::strip_ansi_codes(&coloured), plain, "the same row under the colours");
        assert!(coloured.starts_with(&COLOURS.paint("~", Style::new().yellow().bold())));
        let unchanged = Row {
            change: Change::Same,
            ..row
        };
        assert_eq!(render_row(&unchanged, COLOURS, None), COLOURS.paint(&unchanged.to_string(), crate::theme::muted()));
    }

    #[test]
    fn a_row_shortens_only_its_title_to_the_width() {
        let row = Row {
            title: Some("A very long title about structured illumination microscopy".into()),
            ..paper_row()
        };
        let fitted = render_row(&row, Look::PLAIN, Some(60));
        assert_eq!(console::measure_text_width(&fitted), 60, "{fitted}");
        assert!(fitted.starts_with("+ A very long") && fitted.ends_with("… [ABCD2345] main: index 12 points (1.5s)"));
        assert_eq!(render_row(&row, Look::PLAIN, None), row.to_string(), "piped rows stay whole");
        let narrow = render_row(&row, Look::PLAIN, Some(10));
        assert!(narrow.contains(" A very long… "), "the title keeps a minimum: {narrow}");
    }

    #[test]
    fn log_lines_lead_with_their_level() {
        assert_eq!(log_line(Level::Error, "boom", Look::PLAIN), "error: boom");
        assert_eq!(log_line(Level::Note, "fyi", Look::PLAIN), "note: fyi");
        let warning = log_line(Level::Warning, "careful", COLOURS);
        assert_eq!(console::strip_ansi_codes(&warning), "warning: careful");
        assert_ne!(warning, "warning: careful");
    }

    #[test]
    fn tracing_events_use_the_log_line_format() {
        let buffer = Shared::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .event_format(LogFormat)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(error = "disk full", "the usage log could not be written");
        });
        let output = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf-8");
        assert_eq!(output, "warning: the usage log could not be written error=\"disk full\"\n");
    }

    /// The line of the first item at `now`.
    fn first_item(live: &mut Live, now: Instant) -> Option<String> {
        live.frame_at(now, 40, 100).items.into_iter().next()
    }

    #[test]
    fn an_item_line_follows_its_document_through_the_stages() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 30, true, true), weight(1, 10, true, true)], t0);
        assert_eq!(first_item(&mut live, t0), None, "nothing started yet");
        live.meter.started(0, "Optics notes [ABCD2345]".into(), t0);
        live.meter.stage(0, Stage::Extract);
        let line = first_item(&mut live, t0 + millis(1500)).expect("a line");
        assert!(line.starts_with("⠋   1.5s  Optics notes [ABCD2345]  30 p  queued"), "{line}");

        // Its phases at MinerU: the upload, the server's queue, the parse, the download.
        let phases = [
            (
                MineruEvent::Uploading {
                    bytes: 1000,
                },
                "uploading",
            ),
            (MineruEvent::Uploaded, "queued"),
            (MineruEvent::Parsing, "extracting"),
            (
                MineruEvent::Downloading {
                    bytes: None,
                },
                "downloading",
            ),
        ];
        for (event, shown) in phases {
            live.meter.mineru(0, event, t0 + secs(2));
            let line = first_item(&mut live, t0 + secs(3)).expect("a line");
            assert!(line.ends_with(&format!("30 p  {shown}")), "{line}");
        }

        live.meter.advance(0, Lane::Extract, 30, t0 + secs(4));
        live.meter.stage(0, Stage::Chunk);
        let line = first_item(&mut live, t0 + secs(4)).expect("a line");
        assert!(line.ends_with("extracted ✓, chunking"), "{line}");

        live.meter.stage(0, Stage::Enrich);
        live.meter.queued(0, Lane::Enrich, 30);
        live.meter.reused(0, Lane::Enrich, 10);
        live.meter.stage(0, Stage::Embed);
        live.meter.embedding(0, "e");
        live.meter.queued(0, Lane::Embed, 100);
        live.meter.working(0, Lane::Embed, 5, t0 + secs(6));
        live.meter.advance(0, Lane::Embed, 5, t0 + secs(7));
        let line = first_item(&mut live, t0 + secs(7)).expect("a line");
        assert!(line.ends_with("extracted ✓, enriching 10/30, embedding 5/100"), "{line}");

        live.meter.reused(0, Lane::Enrich, 20);
        live.meter.reused(0, Lane::Embed, 95);
        live.meter.stage(0, Stage::Write);
        let line = first_item(&mut live, t0 + secs(8)).expect("a line");
        assert!(line.ends_with("extracted ✓, enriched ✓, embedded ✓, writing"), "{line}");

        live.meter.finished(0, true, t0 + secs(9));
        let finished = first_item(&mut live, t0 + secs(9)).expect("a line");
        assert!(finished.starts_with("✓   9.0s  Optics notes"), "{finished}");
        assert!(finished.ends_with("extracted ✓, enriched ✓, embedded ✓"), "{finished}");
        // The clock has stopped while the line fades; then the line is gone.
        let fading = first_item(&mut live, t0 + secs(9) + HOLD + millis(500)).expect("still shown");
        assert_eq!(fading, finished);
        assert_eq!(first_item(&mut live, t0 + secs(9) + HOLD + FADE), None);
    }

    #[test]
    fn a_finished_line_fades_through_greys_or_dims() {
        let t0 = Instant::now();
        for (look, escape) in [
            (
                Look {
                    colors: true,
                    greys: true,
                },
                "\u{1b}[38;5;",
            ),
            (
                Look {
                    colors: true,
                    greys: false,
                },
                "\u{1b}[2m",
            ),
        ] {
            let mut live = hidden(look, Work::default());
            live.planned(&(0..2).map(TargetWeight::plain).collect::<Vec<_>>(), t0);
            live.meter.started(0, "query".into(), t0);
            live.meter.finished(0, false, t0 + secs(1));
            let held = first_item(&mut live, t0 + secs(1)).expect("a line");
            assert!(held.contains("✗") && !held.starts_with(escape), "{held:?}");
            let early = first_item(&mut live, t0 + secs(1) + HOLD + millis(100)).expect("a line");
            let late = first_item(&mut live, t0 + secs(1) + HOLD + millis(900)).expect("a line");
            assert!(early.starts_with(escape) && late.starts_with(escape), "{early:?}");
            if look.greys {
                assert_ne!(early, late, "the grey darkens");
            }
        }
    }

    #[test]
    fn the_item_list_fits_the_terminal_height() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&(0..10).map(|id| weight(id, 10, true, false)).collect::<Vec<_>>(), t0);
        for id in 0..10 {
            live.meter.started(id, format!("Paper {id}"), t0);
        }
        // Extract and embed bars and the overall row leave four lines in eight rows.
        let frame = live.frame_at(t0, 8, 100);
        assert_eq!(frame.rows.len(), 3);
        assert_eq!(frame.items.len(), 4);
        assert!(frame.items[0].contains("Paper 0") && frame.items[2].contains("Paper 2"), "{:?}", frame.items);
        assert_eq!(frame.items[3], "  +7 more");
        // A narrow terminal cuts titles first, then the lines.
        let narrow = live.frame_at(t0, 40, 30);
        assert!(narrow.rows.iter().chain(&narrow.items).all(|line| console::measure_text_width(line) <= 30));
    }

    /// Extracts the first of two documents: 1000 bytes up and 100 down in no time, 10 pages parsed
    /// in 20 s from `t0`. Returns the frame while it parses, at 5 s.
    fn extract_first(live: &mut Live, t0: Instant) -> Frame {
        live.meter.started(0, "Paper".into(), t0);
        live.meter.stage(0, Stage::Extract);
        for event in [
            MineruEvent::Uploading {
                bytes: 1000,
            },
            MineruEvent::Uploaded,
            MineruEvent::Parsing,
        ] {
            live.meter.mineru(0, event, t0);
        }
        let parsing = live.frame_at(t0 + secs(5), 40, 100);
        live.meter.mineru(
            0,
            MineruEvent::Parsed {
                took: Some(secs(20)),
                span: None,
            },
            t0 + secs(20),
        );
        for event in [
            MineruEvent::Downloading {
                bytes: Some(100),
            },
            MineruEvent::Downloaded {
                bytes: 100,
            },
        ] {
            live.meter.mineru(0, event, t0 + secs(20));
        }
        live.meter.pages(0, 10);
        live.meter.advance(0, Lane::Extract, 10, t0 + secs(20));
        parsing
    }

    #[test]
    fn bars_wave_until_their_stage_is_measured() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 10, true, false), weight(1, 30, true, false)], t0);
        let frame = extract_first(&mut live, t0);
        assert!(frame.rows.iter().all(|row| row.contains('▁') && !row.contains(" left")), "{:#?}", frame.rows);
        // The wave moves.
        assert_ne!(live.frame_at(t0 + secs(5) + FAST, 40, 100).rows, frame.rows);

        // The other document: 30 pages at 2 s.
        let frame = live.frame_at(t0 + secs(20), 40, 100);
        assert!(frame.rows[0].contains("=>") && frame.rows[0].ends_with("1m 00s left"), "{:#?}", frame.rows);
        assert!(frame.rows[1].contains('▁'), "embedding has received nothing: {:#?}", frame.rows);
    }

    #[test]
    fn a_run_with_one_stage_shows_one_row_with_its_times() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        let extract_only = |id, pages| TargetWeight {
            embed: false,
            ..weight(id, pages, true, false)
        };
        live.planned(&[extract_only(0, 10), extract_only(1, 30)], t0);
        let frame = extract_first(&mut live, t0);
        assert_eq!(frame.rows.len(), 1, "{:#?}", frame.rows);
        assert!(frame.rows[0].ends_with("5.0s elapsed, no estimate yet"), "{:#?}", frame.rows);
        let frame = live.frame_at(t0 + secs(20), 40, 100);
        assert_eq!(frame.rows.len(), 1, "{:#?}", frame.rows);
        assert!(frame.rows[0].starts_with("· extract [======>"), "{:#?}", frame.rows);
        assert!(frame.rows[0].ends_with("10/40 pages      30/min  20.0s elapsed, ≈ 1m 00s left"), "{:#?}", frame.rows);
    }

    #[test]
    fn a_stage_bar_counts_and_times_the_documents_still_to_come() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 10, false, false), weight(1, 10, false, false)], t0);
        live.meter.started(0, "First".into(), t0);
        live.meter.stage(0, Stage::Embed);
        live.meter.embedding(0, "e");
        live.meter.queued(0, Lane::Embed, 8);
        live.meter.working(0, Lane::Embed, 8, t0);
        live.meter.advance(0, Lane::Embed, 8, t0 + secs(8));
        live.meter.stage(0, Stage::Write);
        live.meter.finished(0, true, t0 + secs(8));
        let frame = live.frame_at(t0 + secs(8), 40, 100);
        assert!(frame.rows[0].contains("8/≈16") && frame.rows[0].ends_with("≈ 8.0s left"), "{:#?}", frame.rows);
    }

    #[test]
    fn a_stage_shows_what_its_requests_cost() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 10, false, true), weight(1, 10, false, true)], t0);
        live.meter.started(0, "First".into(), t0);
        live.meter.stage(0, Stage::Enrich);
        live.meter.queued(0, Lane::Enrich, 4);
        live.meter.working(0, Lane::Enrich, 4, t0);
        live.meter.advance(0, Lane::Enrich, 4, t0 + secs(2));
        live.meter.spent(Kind::Enrichment, Some(0.0125));
        let row = |live: &mut Live| live.frame_at(t0 + secs(2), 40, 120).rows[0].clone();
        let priced = row(&mut live);
        assert!(priced.contains("2/s") && priced.contains(" $0.013"), "{priced}");
        // A request without a price makes the sum a lower bound.
        live.meter.spent(Kind::Enrichment, None);
        assert!(row(&mut live).contains("≥ $0.013"), "{}", row(&mut live));
        // Embedding has spent nothing yet: no cost on its row.
        let embed = live.frame_at(t0 + secs(2), 40, 120).rows[1].clone();
        assert!(!embed.contains('$'), "{embed}");
    }

    #[test]
    fn a_finished_stage_shows_how_long_it_took() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 10, false, true), weight(1, 10, false, true)], t0);
        for id in [0, 1] {
            live.meter.started(id, format!("Paper {id}"), t0);
            live.meter.stage(id, Stage::Enrich);
            live.meter.queued(id, Lane::Enrich, 2);
            live.meter.working(id, Lane::Enrich, 2, t0 + secs(1));
            live.meter.advance(id, Lane::Enrich, 2, t0 + secs(3));
            live.meter.stage(id, Stage::Embed);
            live.meter.embedding(id, "e");
            live.meter.queued(id, Lane::Embed, 8);
        }
        live.meter.working(0, Lane::Embed, 8, t0 + secs(3));
        live.meter.advance(0, Lane::Embed, 2, t0 + secs(5));
        let frame = live.frame_at(t0 + secs(6), 40, 120);
        assert!(frame.rows[0].starts_with("✓") && frame.rows[0].contains("2/s"), "{:#?}", frame.rows);
        assert!(frame.rows[0].ends_with("took 2.0s"), "{:#?}", frame.rows);
        assert!(frame.rows[1].ends_with(" left"), "the embedding is still running: {:#?}", frame.rows);
    }

    #[test]
    fn rates_read_per_second_minute_or_hour() {
        assert_eq!(throughput(12.3), "12.3/s");
        assert_eq!(throughput(0.108), "6.5/min");
        assert_eq!(throughput(0.000_6), "2.2/h");
    }

    #[test]
    fn one_document_shows_its_line_and_the_elapsed_time() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.planned(&[weight(0, 300, true, false)], t0);
        live.meter.started(0, "Thesis".into(), t0);
        live.meter.stage(0, Stage::Extract);
        live.meter.mineru(0, MineruEvent::Parsing, t0);
        let frame = live.frame_at(t0 + millis(8300), 40, 100);
        assert_eq!(frame.rows, ["elapsed 8.3s"]);
        assert!(frame.items[0].ends_with("Thesis  300 p  extracting"), "{:?}", frame.items);
    }

    #[test]
    fn the_stage_bar_fills_once_its_time_is_known() {
        let t0 = Instant::now();
        let work = Work::default().targets("search", "queries");
        let mut live = hidden(Look::PLAIN, work);
        live.planned(&(0..2).map(TargetWeight::plain).collect::<Vec<_>>(), t0);
        live.meter.started(0, "query 1".into(), t0);
        live.meter.finished(0, true, t0 + secs(120));
        live.meter.started(1, "query 2".into(), t0 + secs(120));
        let frame = live.frame_at(t0 + secs(200), 40, 100);
        assert!(frame.rows[0].contains(" search [============>"), "{:#?}", frame.rows);
    }

    #[test]
    fn the_display_adds_and_removes_its_lines() {
        let t0 = Instant::now();
        let mut live = hidden(Look::PLAIN, Work::default());
        live.step("listing the Zotero library");
        assert!(live.spinner.is_some());
        live.planned(&[weight(0, 3, true, false), weight(1, 10, false, false)], t0);
        assert!(live.spinner.is_none());
        live.meter.started(0, "First".into(), t0);
        live.meter.started(1, "Second".into(), t0);
        live.redraw(t0);
        assert_eq!((live.rows.len(), live.items.len()), (3, 2));
        live.meter.finished(0, true, t0 + secs(1));
        live.meter.finished(1, true, t0 + secs(1));
        assert_eq!(live.tick(t0 + secs(1)), FAST, "the lines fade");
        assert_eq!(live.items.len(), 2);
        live.redraw(t0 + secs(1) + HOLD + FADE);
        assert_eq!(live.items.len(), 0, "faded lines are removed");
        // A planning step after the run brings the spinner back.
        live.step("looking for open-access PDFs");
        assert!(live.spinner.is_some() && live.rows.is_empty());
        live.clear();
    }

    fn summary() -> ConfigSummary {
        ConfigSummary {
            file: Some("/home/u/.config/laboro/config.toml".into()),
            zotero_library: "users/0".into(),
            zotero_local_api: "http://localhost:23119/api/".into(),
            qdrant_url: public_url(&Url::parse("http://user:secret@localhost:6334").expect("url")),
            embeddings: BTreeMap::from([(
                "qwen3".to_owned(),
                EndpointSummary {
                    model: "qwen3-embedding:0.6b".into(),
                    url: "http://localhost:11434/v1".into(),
                    dimensions: 1024,
                    concurrency: 4,
                    batch_size: 32,
                },
            )]),
            indexes: BTreeMap::from([
                (
                    "main".to_owned(),
                    IndexSummary {
                        collection: "laboro_main".into(),
                        vectors: vec!["body".into(), "keywords".into()],
                        details: vec!["qwen3, context: title, headings".into(), "bm25 (english)".into()],
                    },
                ),
                (
                    "papers".to_owned(),
                    IndexSummary {
                        collection: "laboro_papers".into(),
                        vectors: vec!["paper".into()],
                        details: vec!["qwen3, document: title, abstractNote".into()],
                    },
                ),
            ]),
            mineru_url: "http://127.0.0.1:8000/".into(),
            mineru_tier: "standard".into(),
            mineru_concurrency: 2,
            enrichment: BTreeMap::new(),
            profiles: vec!["hybrid".into(), "notation".into()],
        }
    }

    #[test]
    fn header_shows_indexes_and_endpoints_as_trees_without_credentials() {
        let summary = summary();
        assert_eq!(
            summary.header_within("laboro index eval", None),
            "laboro index eval\n\
             \x20 configuration  /home/u/.config/laboro/config.toml\n\
             \x20 zotero         library users/0, local API http://localhost:23119/api/\n\
             \x20 qdrant         http://localhost:6334/\n\
             \x20 indexes\n\
             \x20 ├─ main → laboro_main\n\
             \x20 │  ├─ body      qwen3, context: title, headings\n\
             \x20 │  └─ keywords  bm25 (english)\n\
             \x20 └─ papers → laboro_papers\n\
             \x20    └─ paper  qwen3, document: title, abstractNote\n\
             \x20 embeddings\n\
             \x20 └─ qwen3  qwen3-embedding:0.6b at http://localhost:11434/v1, 1024 dimensions, batch 32, 4 at a time\n\
             \x20 mineru         http://127.0.0.1:8000/, tier standard, 2 at a time\n\
             \x20 enrichment     off\n\
             \x20 profiles       hybrid, notation\n"
        );
        let narrow = summary.header_within("laboro index eval", Some(40));
        assert!(narrow.lines().all(|line| console::measure_text_width(line) <= 40), "{narrow}");
        assert!(narrow.contains("  └─ qwen3  qwen3-embedding:0.6b at htt…\n"), "{narrow}");
        assert_eq!(
            summary.concurrency(),
            Concurrency {
                enrich: 1,
                embed: BTreeMap::from([("qwen3".to_owned(), 4)]),
                targets: 1,
            }
        );
    }

    #[test]
    fn summary_table_lists_counts_and_total_time() {
        let table = summary_table(&[("indexed", 10), ("failed", 1)], Duration::from_secs(75));
        assert!(table.contains("indexed") && table.contains("10"), "{table}");
        assert!(table.contains("total time") && table.contains("1m 15s"), "{table}");
        let large = summary_table(&[("indexed", 12_345)], Duration::from_secs(1));
        assert!(large.contains("12.3K"), "{large}");
    }
}
