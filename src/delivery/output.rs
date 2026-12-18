//! Output of the index commands: the configuration header, live progress and the summary.
//!
//! When stderr is a terminal, [`Reporter`] shows a spinner naming the planning step, then
//! `indicatif` bars: one per pipeline lane with the attachments in flight, and an overall bar by
//! pages with the elapsed and estimated remaining time; result lines are printed above them. The
//! [`super::meter`] does the counting: pages advance within a document as it moves through the stages.
//! Otherwise it writes the same result lines as plain text with no control sequences. Log lines
//! from `tracing` go through [`init_tracing`]'s writer, which suspends the live display while it
//! writes, so logs never tear it. Colours follow the terminal and `NO_COLOR`.
//!
//! Nothing here prints secrets or the local paths of attachment files: the header shows URLs
//! without credentials and the configuration file's path only.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{IsTerminal as _, Write};
use std::ops::Bound;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use comfy_table::{CellAlignment, Table, presets::UTF8_FULL_CONDENSED};
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressState, ProgressStyle};
use reqwest::Url;
use serde::Serialize;

use super::meter::{Meter, Target};
use crate::config::ResolvedConfig;
use crate::semantic::progress::{Lane, Progress, Stage, Step, TargetId, TargetWeight};
use crate::text::safe_text;

/// The live display log lines must suspend, while one is shown.
static ACTIVE: Mutex<Option<MultiProgress>> = Mutex::new(None);

const TICK: Duration = Duration::from_millis(120);

/// Whether stderr is a terminal, which selects the live display.
pub(crate) fn stderr_is_terminal() -> bool {
    std::io::stderr().is_terminal()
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
    fn style<D>(self, value: D) -> console::StyledObject<D> {
        match self {
            Self::Stdout => console::style(value),
            Self::Stderr => console::style(value).for_stderr(),
        }
    }
}

/// A report or section title: bold on a colour terminal.
pub(crate) fn title(text: &str, stream: Stream) -> String {
    stream.style(text).bold().to_string()
}

/// Marks the outcomes in a progress line: `ok` green, `FAILED` red, `refused` yellow.
fn highlight(line: &str) -> String {
    let style = |word: &str, colour: console::Color| Stream::Stderr.style(word).fg(colour).to_string();
    line.replace(" ok (", &format!(" {} (", style("ok", console::Color::Green)))
        .replace("FAILED", &style("FAILED", console::Color::Red))
        .replace("refused", &style("refused", console::Color::Yellow))
}

/// Installs the global `tracing` subscriber for the binary.
///
/// Logs go to **stderr**: the MCP server speaks JSON-RPC over stdout (the rmcp stdio transport),
/// so logs on stdout would corrupt the protocol stream. `RUST_LOG` filters the levels (for example
/// `RUST_LOG=laboro=debug laboro mcp`); without it only errors are shown. Each event is written in
/// one piece through [`LogWriter`], which suspends a live progress bar meanwhile. ANSI styling is
/// off when stderr is not a terminal or `NO_COLOR` is set.
///
/// Uses `try_init` so a subscriber already installed (e.g. by a test harness) is not clobbered.
pub(crate) fn init_tracing() {
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("error"));
    let _ =
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(stderr_colors()).with_writer(LogWriter).try_init();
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
    /// The enrichment chat model; absent while enrichment is off.
    pub(crate) enrichment_model: Option<String>,
    pub(crate) enrichment_concurrency: Option<usize>,
    /// The profiles `eval` runs, or every configured one for `status`; empty for the other
    /// commands.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) profiles: Vec<String>,
}

/// One embedding endpoint of the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct EndpointSummary {
    pub(crate) model: String,
    pub(crate) url: String,
    /// Absent when the model's native size is used.
    pub(crate) dimensions: Option<u32>,
    pub(crate) concurrency: usize,
}

/// One index of the header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct IndexSummary {
    pub(crate) collection: String,
    pub(crate) vectors: Vec<String>,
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
                        },
                    )
                })
                .collect(),
            mineru_url: public_url(&mineru.url),
            mineru_tier: mineru.tier.as_str().to_owned(),
            mineru_concurrency: mineru.concurrency,
            enrichment_model: enrichment.as_ref().map(|enrichment| enrichment.model.clone()),
            enrichment_concurrency: enrichment.as_ref().map(|enrichment| enrichment.concurrency),
            profiles,
        }
    }

    /// Label and value rows, in display order.
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let embeddings: Vec<String> = self
            .embeddings
            .iter()
            .map(|(name, endpoint)| {
                let dimensions = endpoint
                    .dimensions
                    .map_or_else(|| "native dimensions".to_owned(), |dimensions| format!("{dimensions} dimensions"));
                format!(
                    "{name}: {} at {} ({dimensions}), {} in flight",
                    safe_text(&endpoint.model),
                    endpoint.url,
                    endpoint.concurrency
                )
            })
            .collect();
        let indexes: Vec<String> = self
            .indexes
            .iter()
            .map(|(name, index)| {
                format!("{name}: collection {} ({})", safe_text(&index.collection), index.vectors.join(", "))
            })
            .collect();
        let none = |values: Vec<String>| {
            if values.is_empty() {
                "not configured".to_owned()
            } else {
                values.join("; ")
            }
        };
        let enrichment = match (&self.enrichment_model, self.enrichment_concurrency) {
            (Some(model), Some(count)) => format!("{}, {count} in flight", safe_text(model)),
            (Some(model), None) => safe_text(model),
            (None, _) => "off".to_owned(),
        };
        let mut rows = vec![
            ("configuration", self.file.as_deref().map_or_else(|| "built-in defaults (no file)".to_owned(), safe_text)),
            ("zotero", format!("library {}, local API {}", self.zotero_library, self.zotero_local_api)),
            ("qdrant", self.qdrant_url.clone()),
            ("indexes", none(indexes)),
            ("embeddings", none(embeddings)),
            (
                "mineru",
                format!("{}, tier {}, {} in flight", self.mineru_url, self.mineru_tier, self.mineru_concurrency),
            ),
            ("enrichment", enrichment),
        ];
        if !self.profiles.is_empty() {
            rows.push(("profiles", self.profiles.join(", ")));
        }
        rows
    }

    /// The header block: a title line, then the configuration rows.
    /// It goes to stderr, ahead of the progress display.
    pub(crate) fn header(&self, heading: &str) -> String {
        let mut out = format!("{}\n", title(heading, Stream::Stderr));
        out.push_str(&key_values(&self.rows(), Stream::Stderr));
        out
    }
}

/// Renders `label  value` rows with the values aligned, each line indented by two spaces; labels
/// are dimmed on a colour terminal.
pub(crate) fn key_values(rows: &[(&str, String)], stream: Stream) -> String {
    let width = rows.iter().map(|(label, _)| label.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (label, value) in rows {
        let label = stream.style(format!("{label:<width$}")).dim();
        let _ = writeln!(out, "  {label}  {value}");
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

/// Renders [`Progress`] events: a spinner and progress bars on terminals, plain lines otherwise.
///
/// On a terminal, a spinner names the planning step until the run is planned; then one bar per
/// [`Lane`] with work (extract pages, enrichment requests, embedded chunks, written attachments),
/// each listing up to three targets in flight, and an overall bar weighted by pages with the
/// elapsed time and an estimate of the time left. A document's pages advance on the overall bar
/// as it moves through the stages, and on the extraction bar while MinerU parses it. Result lines
/// are printed above the bars. Off a terminal only the result lines and notes are written.
pub(crate) struct Reporter {
    /// Where result lines and notes go.
    lines: Lines,
    /// The live display on stderr, while one is shown.
    live: Mutex<Option<Live>>,
    /// The unit of the overall bar: `pages`, or `queries` for `eval`.
    unit: &'static str,
}

/// Where a [`Reporter`] writes result lines.
enum Lines {
    /// Above the live display.
    Live,
    Plain(Mutex<Box<dyn Write + Send>>),
}

/// Bar width in characters.
const BAR_WIDTH: usize = 24;
/// Targets named per lane before `+N more`.
const LANE_NAMES: usize = 3;
/// Characters of a target's label shown in a lane.
const LABEL_CHARS: usize = 28;

/// The terminal display: the planning spinner, then the bars and the [`Meter`] behind them.
struct Live {
    multi: MultiProgress,
    colors: bool,
    spinner: Option<ProgressBar>,
    overall: Option<ProgressBar>,
    /// One bar per lane, added once the lane has work.
    lanes: BTreeMap<Lane, ProgressBar>,
    meter: Meter,
    /// The run has one target: a spinner names its step instead of the page bars.
    single: bool,
}

impl Reporter {
    /// A live display when stderr is a terminal, plain stderr lines otherwise. `unit` names what
    /// the overall bar counts.
    pub(crate) fn stderr(unit: &'static str) -> Self {
        if stderr_is_terminal() {
            Self {
                lines: Lines::Live,
                live: Mutex::new(Some(Live::new(stderr_colors()))),
                unit,
            }
        } else {
            Self::plain(Box::new(std::io::stderr()), unit)
        }
    }

    /// Plain lines on stdout (dry runs, whose plan is the command's output), with the planning
    /// spinner on stderr when it is a terminal. The spinner is cleared before the first line.
    pub(crate) fn stdout() -> Self {
        Self {
            lines: Lines::Plain(Mutex::new(Box::new(std::io::stdout()))),
            live: Mutex::new(stderr_is_terminal().then(|| Live::new(stderr_colors()))),
            unit: "pages",
        }
    }

    fn plain(writer: Box<dyn Write + Send>, unit: &'static str) -> Self {
        Self {
            lines: Lines::Plain(Mutex::new(writer)),
            live: Mutex::new(None),
            unit,
        }
    }

    /// Whether the live bars are drawn (and the summary should be a table).
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.lines, Lines::Live)
    }

    /// Removes the display; plain output is unaffected. Idempotent.
    pub(crate) fn finish(&self) {
        if let Some(live) = self.live().take() {
            live.clear();
        }
    }

    /// Runs `write` (which prints to stdout or stderr) with the display hidden.
    pub(crate) fn suspend<R>(&self, write: impl FnOnce() -> R) -> R {
        let multi = self.live().as_ref().map(|live| live.multi.clone());
        match multi {
            Some(multi) => multi.suspend(write),
            None => write(),
        }
    }

    /// Sets the planning spinner's text (what the command is doing); a no-op without a spinner.
    pub(crate) fn message(&self, text: &str) {
        if let Some(spinner) = self.live().as_ref().and_then(|live| live.spinner.as_ref()) {
            spinner.set_message(text.to_owned());
        }
    }

    fn live(&self) -> MutexGuard<'_, Option<Live>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies `update` to the live display, if any, and redraws it.
    fn update(&self, update: impl FnOnce(&mut Live)) {
        if let Some(live) = self.live().as_mut() {
            update(live);
            live.refresh(self.unit);
        }
    }

    fn write_line(&self, line: &str) {
        match &self.lines {
            Lines::Live => match self.live().as_ref() {
                Some(live) => {
                    let line = if live.colors {
                        highlight(line)
                    } else {
                        line.to_owned()
                    };
                    let _ = live.multi.println(line);
                }
                None => eprintln!("{line}"),
            },
            Lines::Plain(writer) => {
                // Plain lines replace the planning spinner for good.
                self.finish();
                let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = writeln!(writer, "{line}");
                let _ = writer.flush();
            }
        }
    }
}

/// A bar that draws nothing until it is added to the display.
fn hidden_bar(length: u64) -> ProgressBar {
    ProgressBar::with_draw_target(Some(length), ProgressDrawTarget::hidden())
}

fn style(template: &str) -> ProgressStyle {
    ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_bar())
}

/// The first `LABEL_CHARS` characters of a label, with an ellipsis when cut.
fn short_label(label: &str) -> String {
    if label.chars().count() <= LABEL_CHARS {
        return label.to_owned();
    }
    let mut short: String = label.chars().take(LABEL_CHARS - 1).collect();
    short.push('…');
    short
}

/// A target's page count, `~` marking a size-based estimate: `~300`.
fn page_count(target: &Target) -> String {
    let approximate = if target.estimated {
        "~"
    } else {
        ""
    };
    format!("{approximate}{}", crate::format::count(u64::from(target.pages)))
}

/// `Optics notes (12 p), Thesis (~300 p), +2 more`.
fn in_flight<'a>(targets: impl Iterator<Item = &'a Target>) -> String {
    names(targets, |target| format!("{} ({} p)", target.label, page_count(target)))
}

/// Up to [`LANE_NAMES`] targets as `describe` names them, then `+N more`.
fn names<'a>(targets: impl Iterator<Item = &'a Target>, describe: impl Fn(&Target) -> String) -> String {
    let targets: Vec<&Target> = targets.collect();
    let mut names: Vec<String> = targets.iter().take(LANE_NAMES).map(|target| describe(target)).collect();
    if targets.len() > LANE_NAMES {
        names.push(format!("+{} more", targets.len() - LANE_NAMES));
    }
    names.join(", ")
}

/// An extraction lane entry: `Thesis (~300 p) parsing 1m 12s`, or `queued` until MinerU starts
/// parsing it.
fn extracting(target: &Target, now: Instant) -> String {
    let state = target
        .parsing_for(now)
        .map_or_else(|| "queued".to_owned(), |parsing| format!("parsing {}", crate::format::duration(parsing)));
    format!("{} ({} p) {state}", target.label, page_count(target))
}

/// What a single target is doing, for the one-document display: `Thesis (~300 p): embedding
/// 20/80`.
fn activity(target: &Target, now: Instant) -> String {
    let step = |verb: &str, lane: Lane| {
        let units = target.units(lane);
        if units.total > 0 {
            format!("{verb} {}/{}", crate::format::count(units.done), crate::format::count(units.total))
        } else {
            verb.to_owned()
        }
    };
    let doing = match target.stage {
        None => "waiting".to_owned(),
        Some(Stage::Extract) => target.parsing_for(now).map_or_else(
            || "waiting for MinerU".to_owned(),
            |parsing| format!("parsing in MinerU for {}", crate::format::duration(parsing)),
        ),
        Some(Stage::Read) => "reading the MinerU result".to_owned(),
        Some(Stage::Chunk) => "chunking".to_owned(),
        Some(Stage::Enrich) => step("enriching", Lane::Enrich),
        Some(Stage::Embed) => step("embedding", Lane::Embed),
        Some(Stage::Write) => "writing".to_owned(),
    };
    if target.label.is_empty() {
        doing
    } else {
        format!("{} ({} p): {doing}", target.label, page_count(target))
    }
}

impl Live {
    /// The display on stderr, registered so that log lines suspend it.
    fn new(colors: bool) -> Self {
        let live = Self::with_target(ProgressDrawTarget::stderr(), colors);
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(live.multi.clone());
        live
    }

    fn with_target(target: ProgressDrawTarget, colors: bool) -> Self {
        let multi = MultiProgress::with_draw_target(target);
        let spinner = hidden_bar(0);
        spinner.set_style(style(if colors {
            "{spinner:.green} {elapsed_precise} {wide_msg}"
        } else {
            "{spinner} {elapsed_precise} {wide_msg}"
        }));
        spinner.set_message("starting");
        let spinner = multi.add(spinner);
        spinner.enable_steady_tick(TICK);
        Self {
            multi,
            colors,
            spinner: Some(spinner),
            overall: None,
            lanes: BTreeMap::new(),
            meter: Meter::default(),
            single: false,
        }
    }

    fn clear(self) {
        let bars = self.spinner.iter().chain(&self.overall).chain(self.lanes.values());
        for bar in bars {
            bar.finish_and_clear();
        }
        let _ = self.multi.clear();
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn bar_style(&self, colour: &str) -> ProgressStyle {
        let bar = if self.colors {
            format!("{{bar:{BAR_WIDTH}.{colour}}}")
        } else {
            format!("{{bar:{BAR_WIDTH}}}")
        };
        style(&format!("{{prefix:>8}} [{bar}] {{done:>6}}/{{total:<6}} {{wide_msg}}"))
            .with_key("done", |state: &ProgressState, out: &mut dyn std::fmt::Write| {
                let _ = out.write_str(&crate::format::count(state.pos()));
            })
            .with_key("total", |state: &ProgressState, out: &mut dyn std::fmt::Write| {
                let _ = out.write_str(&crate::format::count(state.len().unwrap_or(0)));
            })
            .progress_chars("=> ")
    }

    fn planned(&mut self, targets: &[TargetWeight]) {
        if let Some(spinner) = self.spinner.take() {
            spinner.finish_and_clear();
            self.multi.remove(&spinner);
        }
        self.meter.planned(targets, Instant::now());
        if self.overall.is_none() {
            let overall = hidden_bar(0);
            // One document: its pages advance only at its end, so a spinner shows what it is doing.
            self.single = self.meter.planned_count() == 1;
            overall.set_style(if self.single {
                style(if self.colors {
                    "{spinner:.green} {elapsed_precise} {wide_msg}"
                } else {
                    "{spinner} {elapsed_precise} {wide_msg}"
                })
            } else {
                self.bar_style("green")
            });
            overall.set_prefix("overall");
            let overall = self.multi.add(overall);
            overall.enable_steady_tick(TICK);
            self.overall = Some(overall);
        }
    }

    fn refresh(&mut self, unit: &str) {
        let Some(overall) = self.overall.clone() else {
            return;
        };
        let now = Instant::now();
        if self.single {
            if let Some(target) = self.meter.targets().next() {
                overall.set_message(activity(target, now));
            }
            return;
        }
        let view = self.meter.view(now);
        for (lane, count) in Lane::ALL.into_iter().zip(view.lanes) {
            let targets = self.meter.targets().filter(|target| target.in_lane(lane));
            let names = if lane == Lane::Extract {
                names(targets, |target| extracting(target, now))
            } else {
                in_flight(targets)
            };
            if !self.lanes.contains_key(&lane) && count.total > 0 {
                let next = self.lanes.range((Bound::Excluded(lane), Bound::Unbounded)).next().map(|(_, bar)| bar);
                let bar = hidden_bar(count.total);
                bar.set_style(self.bar_style("cyan/blue"));
                bar.set_prefix(lane.label());
                let bar = self.multi.insert_before(next.unwrap_or(&overall), bar);
                self.lanes.insert(lane, bar);
            }
            if let Some(bar) = self.lanes.get(&lane) {
                bar.set_length(count.total);
                bar.set_position(count.done.min(count.total));
                bar.set_message(format!("{}  {names}", lane.unit()));
            }
        }
        let left = view.left.map_or_else(
            || "no estimate until a document completes".to_owned(),
            |left| format!("about {} left", crate::format::duration(left)),
        );
        // Without lanes (eval), the overall bar names what is in flight.
        let names = if self.lanes.is_empty() {
            in_flight_labels(self.meter.targets())
        } else {
            String::new()
        };
        overall.set_length(view.overall.total);
        overall.set_position(view.overall.done.min(view.overall.total));
        overall.set_message(format!("{unit}  {} elapsed, {left}  {names}", crate::format::duration(view.elapsed)));
    }
}

/// The labels of started targets, for displays without lanes.
fn in_flight_labels<'a>(targets: impl Iterator<Item = &'a Target>) -> String {
    targets.filter(|target| !target.label.is_empty()).map(|target| target.label.as_str()).collect::<Vec<_>>().join(", ")
}

impl Progress for Reporter {
    fn step(&self, step: Step) {
        self.message(&step.to_string());
    }

    fn planned(&self, targets: &[TargetWeight]) {
        if self.is_live() {
            self.update(|live| live.planned(targets));
        }
    }

    fn started(&self, id: TargetId, label: &str) {
        self.update(|live| {
            if let Some(target) = live.meter.target_mut(id) {
                target.label = short_label(&safe_text(label));
            }
        });
    }

    fn stage(&self, id: TargetId, stage: Stage) {
        self.update(|live| live.meter.stage(id, stage, Instant::now()));
    }

    fn parsing(&self, id: TargetId) {
        self.update(|live| live.meter.parsing(id, Instant::now()));
    }

    fn pages(&self, id: TargetId, pages: u32) {
        self.update(|live| live.meter.pages(id, pages));
    }

    fn queued(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live| live.meter.queued(id, lane, units));
    }

    fn advance(&self, id: TargetId, lane: Lane, units: u64) {
        self.update(|live| live.meter.advance(id, lane, units, Instant::now()));
    }

    fn finished(&self, id: TargetId, line: Option<&str>) {
        if let Some(line) = line {
            self.write_line(line);
        }
        self.update(|live| live.meter.finished(id, Instant::now()));
    }

    fn note(&self, line: &str) {
        self.write_line(line);
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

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

    #[test]
    fn plain_output_is_one_line_per_result_without_control_sequences() {
        let buffer = Shared::default();
        let reporter = Reporter::plain(Box::new(buffer.clone()), "pages");
        assert!(!reporter.is_live());
        reporter.step(Step::ListingLibrary);
        reporter.planned(&[weight(0, 12, true), weight(1, 3, false)]);
        reporter.note("index: skip [SKIP0001] (not an indexable PDF or file unavailable)");
        reporter.started(0, "Paper [ABCD2345]");
        reporter.stage(0, Stage::Extract);
        reporter.advance(0, Lane::Extract, 12);
        reporter.stage(0, Stage::Enrich);
        reporter.queued(0, Lane::Enrich, 4);
        reporter.finished(0, Some("index: index Paper [ABCD2345] 12 chunks (1.5s)"));
        reporter.started(1, "query 1: text");
        reporter.finished(1, None);
        reporter.finish();
        let output = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf-8");
        assert_eq!(
            output,
            "index: skip [SKIP0001] (not an indexable PDF or file unavailable)\n\
             index: index Paper [ABCD2345] 12 chunks (1.5s)\n"
        );
        assert!(!output.contains('\u{1b}') && !output.contains('\r'), "no control sequences");
    }

    fn weight(id: TargetId, pages: u32, extract: bool) -> TargetWeight {
        TargetWeight {
            id,
            pages,
            estimated: false,
            extract,
            enrich: false,
            embed: true,
            write: true,
        }
    }

    #[test]
    fn the_display_adds_a_bar_per_lane_with_work() {
        let mut live = Live::with_target(ProgressDrawTarget::hidden(), false);
        live.planned(&[weight(0, 3, true), weight(1, 10, false)]);
        live.meter.stage(0, Stage::Extract, Instant::now());
        live.meter.parsing(0, Instant::now());
        live.meter.queued(1, Lane::Embed, 40);
        live.refresh("pages");
        assert_eq!(live.lanes.keys().copied().collect::<Vec<_>>(), [Lane::Extract, Lane::Embed, Lane::Write]);
        live.clear();
    }

    #[test]
    fn one_document_shows_its_step_instead_of_page_bars() {
        let mut live = Live::with_target(ProgressDrawTarget::hidden(), false);
        live.planned(&[weight(0, 30, true)]);
        let now = Instant::now();
        live.meter.stage(0, Stage::Extract, now);
        live.refresh("pages");
        assert!(live.lanes.is_empty());
        let target = live.meter.targets().next().map(|target| activity(target, now));
        assert_eq!(target.as_deref(), Some("waiting for MinerU"));

        live.meter.parsing(0, now);
        live.meter.pages(0, 30);
        live.meter.advance(0, Lane::Extract, 30, now);
        live.meter.stage(0, Stage::Embed, now);
        live.meter.queued(0, Lane::Embed, 80);
        live.meter.advance(0, Lane::Embed, 20, now);
        live.refresh("pages");
        assert!(live.lanes.is_empty());
        let target = live.meter.targets().next().map(|target| activity(target, now));
        assert_eq!(target.as_deref(), Some("embedding 20/80"));
        live.clear();
    }

    #[test]
    fn lanes_name_up_to_three_targets_in_flight() {
        let target = |label: &str, pages, estimated| {
            let mut target = Target::default();
            target.label = label.to_owned();
            target.pages = pages;
            target.estimated = estimated;
            target
        };
        let targets = [target("Optics notes", 12, false), target("Thesis", 300, true), target("A", 1, false)];
        assert_eq!(in_flight(targets.iter()), "Optics notes (12 p), Thesis (~300 p), A (1 p)");
        let more = [target("B", 2, false), target("C", 3, false)];
        assert_eq!(in_flight(targets.iter().chain(&more)), "Optics notes (12 p), Thesis (~300 p), A (1 p), +2 more");
        assert_eq!(short_label(&"x".repeat(40)).chars().count(), LABEL_CHARS);
    }

    #[test]
    fn header_names_the_configuration_and_concurrency_without_credentials() {
        let summary = ConfigSummary {
            file: Some("/home/u/.config/laboro/config.toml".into()),
            zotero_library: "users/0".into(),
            zotero_local_api: "http://localhost:23119/api/".into(),
            qdrant_url: public_url(&Url::parse("http://user:secret@localhost:6334").expect("url")),
            embeddings: BTreeMap::from([(
                "qwen3".to_owned(),
                EndpointSummary {
                    model: "qwen3-embedding:0.6b".into(),
                    url: "http://localhost:11434/v1".into(),
                    dimensions: None,
                    concurrency: 4,
                },
            )]),
            indexes: BTreeMap::from([(
                "main".to_owned(),
                IndexSummary {
                    collection: "laboro_main".into(),
                    vectors: vec!["body".into(), "keywords".into()],
                },
            )]),
            mineru_url: "http://127.0.0.1:8000/".into(),
            mineru_tier: "standard".into(),
            mineru_concurrency: 2,
            enrichment_model: None,
            enrichment_concurrency: None,
            profiles: vec!["hybrid".into(), "notation".into()],
        };
        assert_eq!(
            summary.header("laboro index eval"),
            "laboro index eval\n\
             \x20 configuration  /home/u/.config/laboro/config.toml\n\
             \x20 zotero         library users/0, local API http://localhost:23119/api/\n\
             \x20 qdrant         http://localhost:6334/\n\
             \x20 indexes        main: collection laboro_main (body, keywords)\n\
             \x20 embeddings     qwen3: qwen3-embedding:0.6b at http://localhost:11434/v1 (native dimensions), 4 in \
             flight\n\
             \x20 mineru         http://127.0.0.1:8000/, tier standard, 2 in flight\n\
             \x20 enrichment     off\n\
             \x20 profiles       hybrid, notation\n"
        );
        let enriched = ConfigSummary {
            enrichment_model: Some("gemma4:e2b".into()),
            enrichment_concurrency: Some(8),
            ..summary
        };
        assert!(enriched.header("t").contains("  enrichment     gemma4:e2b, 8 in flight\n"));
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
