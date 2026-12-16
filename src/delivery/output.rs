//! Output of the index commands: the configuration header, live progress and the summary.
//!
//! When stderr is a terminal, [`Reporter`] draws an `indicatif` progress bar (done/total, elapsed,
//! ETA, the current attachment and its stage) and prints result lines above it; otherwise it
//! writes the same result lines as plain text with no control sequences. Log lines from `tracing`
//! go through [`init_tracing`]'s writer, which suspends a live bar while it writes, so logs never
//! tear the display. Colours follow the terminal and `NO_COLOR`.
//!
//! Nothing here prints secrets or the local paths of attachment files: the header shows URLs
//! without credentials and the configuration file's path only.

use std::fmt::Write as _;
use std::io::{IsTerminal as _, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use comfy_table::{CellAlignment, Table, presets::UTF8_FULL_CONDENSED};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use reqwest::Url;
use serde::Serialize;

use crate::config::ResolvedConfig;
use crate::semantic::progress::{Progress, Stage};
use crate::semantic::search::SearchMode;
use crate::text::safe_text;

/// The live bar log lines must suspend, while one is shown.
static ACTIVE_BAR: Mutex<Option<ProgressBar>> = Mutex::new(None);

const TICK: Duration = Duration::from_millis(120);

/// Whether stderr is a terminal, which selects the live display.
pub(crate) fn stderr_is_terminal() -> bool {
    std::io::stderr().is_terminal()
}

/// Colours are used on terminals unless `NO_COLOR` is set to a non-empty value.
fn colors_enabled(terminal: bool) -> bool {
    terminal && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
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
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(colors_enabled(stderr_is_terminal()))
        .with_writer(LogWriter)
        .try_init();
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
        let bar = ACTIVE_BAR.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match bar {
            Some(bar) => bar.suspend(write),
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
    pub(crate) collection: String,
    /// Absent while `[embedding]` is not configured.
    pub(crate) embedding_model: Option<String>,
    pub(crate) embedding_url: Option<String>,
    /// `[embedding].dimensions`; absent when the model's native size is used.
    pub(crate) embedding_dimensions: Option<u32>,
    pub(crate) mineru_url: String,
    pub(crate) mineru_tier: String,
    /// The enrichment chat model; absent while enrichment is off.
    pub(crate) enrichment_model: Option<String>,
    /// Shown by `eval` and `status` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) search_mode: Option<SearchMode>,
}

/// A URL without user name or password.
fn public_url(url: &Url) -> String {
    let mut url = url.clone();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.to_string()
}

impl ConfigSummary {
    pub(crate) fn new(file: Option<&Path>, config: &ResolvedConfig, search_mode: Option<SearchMode>) -> Self {
        let library = config.library_identity();
        let embedding = config.embedding().ok();
        let mineru = config.mineru();
        let qdrant = config.qdrant();
        Self {
            file: file.map(|path| path.display().to_string()),
            zotero_library: format!("{}/{}", library.library_type.as_str(), library.library_id),
            zotero_local_api: public_url(&config.zotero_capability_value(None).local_base_url),
            qdrant_url: public_url(&qdrant.url),
            collection: qdrant.collection,
            embedding_model: embedding.as_ref().map(|embedding| embedding.model.clone()),
            embedding_url: embedding.as_ref().map(|embedding| public_url(&embedding.base_url)),
            embedding_dimensions: embedding.as_ref().and_then(|embedding| embedding.dimensions),
            mineru_url: public_url(&mineru.url),
            mineru_tier: mineru.tier.as_str().to_owned(),
            enrichment_model: config.enrichment().map(|enrichment| enrichment.model),
            search_mode,
        }
    }

    /// Label and value rows, in display order.
    pub(crate) fn rows(&self) -> Vec<(&'static str, String)> {
        let embedding = match (&self.embedding_model, &self.embedding_url) {
            (Some(model), Some(url)) => {
                let dimensions = self
                    .embedding_dimensions
                    .map_or_else(|| "native dimensions".to_owned(), |dimensions| format!("{dimensions} dimensions"));
                format!("{} at {url} ({dimensions})", safe_text(model))
            }
            _ => "not configured".to_owned(),
        };
        let mut rows = vec![
            ("configuration", self.file.as_deref().map_or_else(|| "built-in defaults (no file)".to_owned(), safe_text)),
            ("zotero", format!("library {}, local API {}", self.zotero_library, self.zotero_local_api)),
            ("qdrant", format!("{}, collection {}", self.qdrant_url, safe_text(&self.collection))),
            ("embedding", embedding),
            ("mineru", format!("{}, tier {}", self.mineru_url, self.mineru_tier)),
            ("enrichment", self.enrichment_model.as_deref().map_or_else(|| "off".to_owned(), safe_text)),
        ];
        if let Some(mode) = self.search_mode {
            rows.push(("search", mode.to_string()));
        }
        rows
    }

    /// The header block: a title line, then the configuration rows.
    pub(crate) fn header(&self, title: &str) -> String {
        let mut out = format!("{title}\n");
        out.push_str(&key_values(&self.rows()));
        out
    }
}

/// Renders `label  value` rows with the values aligned, each line indented by two spaces.
pub(crate) fn key_values(rows: &[(&str, String)]) -> String {
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    let mut out = String::new();
    for (label, value) in rows {
        let _ = writeln!(out, "  {label:<width$}  {value}");
    }
    out
}

/// A two-column summary table (`label`, count) followed by the total time.
pub(crate) fn summary_table(rows: &[(&str, usize)], elapsed: Duration) -> String {
    let mut table = Table::new();
    table.load_style(UTF8_FULL_CONDENSED.with_rounded_corners());
    for (label, count) in rows {
        table.add_row(vec![(*label).to_owned(), count.to_string()]);
    }
    table.add_row(vec!["total time".to_owned(), duration(elapsed)]);
    if let Some(column) = table.column_mut(1) {
        column.set_cell_alignment(CellAlignment::Right);
    }
    table.to_string()
}

/// `12.3s`, `4m 05s` or `2h 03m`.
fn duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => format!("{:.1}s", elapsed.as_secs_f32()),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// Where a [`Reporter`] draws.
enum Sink {
    Live(ProgressBar),
    Plain(Mutex<Box<dyn Write + Send>>),
}

/// Renders [`Progress`] events: a live bar on terminals, plain lines otherwise.
pub(crate) struct Reporter {
    sink: Sink,
    /// The current target's label, kept to prefix its stages.
    label: Mutex<String>,
}

impl Reporter {
    /// A live bar when stderr is a terminal, plain stderr lines otherwise.
    pub(crate) fn stderr() -> Self {
        if stderr_is_terminal() {
            Self::live(colors_enabled(true))
        } else {
            Self::plain(Box::new(std::io::stderr()))
        }
    }

    /// Plain lines on stdout: dry runs, whose plan is the command's output.
    pub(crate) fn stdout() -> Self {
        Self::plain(Box::new(std::io::stdout()))
    }

    fn plain(writer: Box<dyn Write + Send>) -> Self {
        Self {
            sink: Sink::Plain(Mutex::new(writer)),
            label: Mutex::new(String::new()),
        }
    }

    fn live(colors: bool) -> Self {
        let bar = ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr());
        bar.set_style(style(if colors {
            "{spinner:.green} {elapsed_precise} {wide_msg}"
        } else {
            "{spinner} {elapsed_precise} {wide_msg}"
        }));
        bar.set_message("listing targets");
        bar.enable_steady_tick(TICK);
        *ACTIVE_BAR.lock().unwrap_or_else(PoisonError::into_inner) = Some(bar.clone());
        Self {
            sink: Sink::Live(bar),
            label: Mutex::new(String::new()),
        }
    }

    /// Whether the live bar is drawn (and the summary should be a table).
    pub(crate) fn is_live(&self) -> bool {
        matches!(self.sink, Sink::Live(_))
    }

    /// Removes the bar; plain output is unaffected. Idempotent.
    pub(crate) fn finish(&self) {
        if let Sink::Live(bar) = &self.sink {
            bar.finish_and_clear();
            *ACTIVE_BAR.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    fn write_line(&self, line: &str) {
        match &self.sink {
            Sink::Live(bar) => bar.println(line),
            Sink::Plain(writer) => {
                let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = writeln!(writer, "{line}");
                let _ = writer.flush();
            }
        }
    }

    fn label(&self) -> std::sync::MutexGuard<'_, String> {
        self.label.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn style(template: &str) -> ProgressStyle {
    ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_bar())
}

impl Progress for Reporter {
    fn planned(&self, total: usize) {
        if let Sink::Live(bar) = &self.sink {
            let colors = colors_enabled(true);
            bar.set_style(
                style(if colors {
                    "{spinner:.green} {elapsed_precise} [{bar:30.cyan/blue}] {pos}/{len} ETA {eta}  {wide_msg}"
                } else {
                    "{spinner} {elapsed_precise} [{bar:30}] {pos}/{len} ETA {eta}  {wide_msg}"
                })
                .progress_chars("=> "),
            );
            bar.set_length(total as u64);
            bar.set_position(0);
            bar.reset_eta();
            bar.set_message("");
        }
    }

    fn started(&self, label: &str) {
        let label = safe_text(label);
        if let Sink::Live(bar) = &self.sink {
            bar.set_message(label.clone());
        }
        *self.label() = label;
    }

    fn stage(&self, stage: Stage) {
        if let Sink::Live(bar) = &self.sink {
            // The stage goes first so that truncating a long title keeps it visible.
            bar.set_message(format!("{:<11} {}", stage.to_string(), self.label()));
        }
    }

    fn finished(&self, line: Option<&str>) {
        if let Some(line) = line {
            self.write_line(line);
        }
        if let Sink::Live(bar) = &self.sink {
            bar.inc(1);
        }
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
        let reporter = Reporter::plain(Box::new(buffer.clone()));
        assert!(!reporter.is_live());
        reporter.planned(2);
        reporter.note("index: skip [SKIP0001] (not an indexable PDF or file unavailable)");
        reporter.started("Paper [ABCD2345]");
        reporter.stage(Stage::Extract);
        reporter.stage(Stage::Enrich {
            done: 1,
            total: 4,
        });
        reporter.finished(Some("index: index Paper [ABCD2345] 12 chunks (1.5s)"));
        reporter.started("query 1: text");
        reporter.finished(None);
        reporter.finish();
        let output = String::from_utf8(buffer.0.lock().expect("buffer").clone()).expect("utf-8");
        assert_eq!(
            output,
            "index: skip [SKIP0001] (not an indexable PDF or file unavailable)\n\
             index: index Paper [ABCD2345] 12 chunks (1.5s)\n"
        );
        assert!(!output.contains('\u{1b}') && !output.contains('\r'), "no control sequences");
    }

    #[test]
    fn header_names_the_configuration_without_credentials() {
        let summary = ConfigSummary {
            file: Some("/home/u/.config/laboro/config.toml".into()),
            zotero_library: "users/0".into(),
            zotero_local_api: "http://localhost:23119/api/".into(),
            qdrant_url: public_url(&Url::parse("http://user:secret@localhost:6334").expect("url")),
            collection: "zotero".into(),
            embedding_model: Some("qwen3-embedding:0.6b".into()),
            embedding_url: Some("http://localhost:11434/v1".into()),
            embedding_dimensions: None,
            mineru_url: "http://127.0.0.1:8000/".into(),
            mineru_tier: "standard".into(),
            enrichment_model: None,
            search_mode: Some(SearchMode::Hybrid),
        };
        assert_eq!(
            summary.header("laboro index eval"),
            "laboro index eval\n\
             \x20 configuration  /home/u/.config/laboro/config.toml\n\
             \x20 zotero         library users/0, local API http://localhost:23119/api/\n\
             \x20 qdrant         http://localhost:6334/, collection zotero\n\
             \x20 embedding      qwen3-embedding:0.6b at http://localhost:11434/v1 (native dimensions)\n\
             \x20 mineru         http://127.0.0.1:8000/, tier standard\n\
             \x20 enrichment     off\n\
             \x20 search         hybrid\n"
        );
    }

    #[test]
    fn summary_table_lists_counts_and_total_time() {
        let table = summary_table(&[("indexed", 10), ("failed", 1)], Duration::from_secs(75));
        assert!(table.contains("indexed") && table.contains("10"), "{table}");
        assert!(table.contains("total time") && table.contains("1m 15s"), "{table}");
        assert_eq!(duration(Duration::from_millis(12_340)), "12.3s");
        assert_eq!(duration(Duration::from_secs(7380)), "2h 03m");
    }
}
