//! The append-only usage log, `<cache_dir>/usage.jsonl`.
//!
//! Every command run and MCP tool call that sends model requests appends one JSON line per
//! endpoint (and, while indexing, per index and vector) it used: quantities and provider-reported
//! costs, never prices, so `laboro usage` prices them when it reports. Lines hold no query or
//! document text, URLs or keys. Requests with a provider cost and requests without one get
//! separate lines, so a line's `cost` always covers all of its requests. A write takes an
//! exclusive lock on the file for the append; a failed write is logged and never fails the run.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::semantic::usage::{Key, Kind, Ledger, Quantities, Tally};

const FILE_NAME: &str = "usage.jsonl";

/// What a log line was spent on, besides its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Context {
    /// RFC 3339, UTC.
    pub(crate) at: String,
    /// `sync`, `rebuild`, `search`, `eval` or `mcp`.
    pub(crate) command: String,
    /// The MCP tool, for `mcp`.
    pub(crate) tool: Option<String>,
}

impl Context {
    pub(crate) fn now(command: &str, tool: Option<&str>) -> Self {
        Self {
            at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            command: command.to_owned(),
            tool: tool.map(str::to_owned),
        }
    }
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Line {
    pub(crate) at: String,
    pub(crate) command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) index: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vector: Option<String>,
    pub(crate) kind: Kind,
    pub(crate) endpoint: String,
    pub(crate) model: String,
    pub(crate) requests: u64,
    /// Embedding and rerank tokens; null when no response reported them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) tokens: Option<Option<u64>>,
    /// Embedding tokens of images; absent (zero) when none were embedded.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) image_tokens: u64,
    /// Enrichment prompt tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) input_tokens: Option<Option<u64>>,
    /// Of `input_tokens`: read from the provider's prompt cache; absent (zero) when none were.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) cached_input_tokens: u64,
    /// Of `input_tokens`: written to the provider's prompt cache; absent (zero) when none were.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) cache_write_tokens: u64,
    /// Enrichment completion tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output_tokens: Option<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) searches: Option<u64>,
    /// Requests whose response reported no token count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) unreported: u64,
    /// The provider-reported cost of the line's requests; null when the provider reported none.
    #[serde(default)]
    pub(crate) cost: Option<f64>,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Line {
    /// The ledger's lines: per key, one for requests priced from the configuration and one for
    /// requests with a provider cost, each only when non-empty.
    pub(crate) fn of(ledger: &Ledger, context: &Context) -> Vec<Self> {
        let mut lines = Vec::new();
        for (key, tally) in &ledger.entries {
            for (quantities, cost) in [(tally.priced, None), (tally.charged, Some(tally.charged_cost))] {
                if quantities.requests > 0 {
                    lines.push(Self::new(key, &quantities, cost, context));
                }
            }
        }
        lines
    }

    fn new(key: &Key, quantities: &Quantities, cost: Option<f64>, context: &Context) -> Self {
        let known = |count: u64| (quantities.unreported < quantities.requests).then_some(count);
        let enrichment = key.kind == Kind::Enrichment;
        Self {
            at: context.at.clone(),
            command: context.command.clone(),
            tool: context.tool.clone(),
            profile: key.profile.clone(),
            index: key.index.clone(),
            vector: key.vector.clone(),
            kind: key.kind,
            endpoint: key.endpoint.clone(),
            model: key.model.clone(),
            requests: quantities.requests,
            tokens: (!enrichment).then(|| known(quantities.input_tokens)),
            image_tokens: quantities.image_tokens,
            input_tokens: enrichment.then(|| known(quantities.input_tokens)),
            cached_input_tokens: quantities.cached_input_tokens,
            cache_write_tokens: quantities.cache_write_tokens,
            output_tokens: enrichment.then(|| known(quantities.output_tokens)),
            searches: (key.kind == Kind::Rerank).then_some(quantities.searches),
            unreported: quantities.unreported,
            cost,
        }
    }

    /// The line's key and tally, for summing.
    pub(crate) fn entry(&self) -> (Key, Tally) {
        let key = Key {
            profile: self.profile.clone(),
            index: self.index.clone(),
            vector: self.vector.clone(),
            kind: self.kind,
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
        };
        let quantities = Quantities {
            requests: self.requests,
            input_tokens: self.tokens.flatten().or(self.input_tokens.flatten()).unwrap_or(0),
            image_tokens: self.image_tokens,
            cached_input_tokens: self.cached_input_tokens,
            cache_write_tokens: self.cache_write_tokens,
            output_tokens: self.output_tokens.flatten().unwrap_or(0),
            searches: self.searches.unwrap_or(0),
            unreported: self.unreported,
        };
        let tally = match self.cost {
            Some(cost) => Tally {
                charged: quantities,
                charged_cost: cost,
                ..Tally::default()
            },
            None => Tally {
                priced: quantities,
                ..Tally::default()
            },
        };
        (key, tally)
    }
}

/// `<cache_dir>/usage.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageLog {
    path: PathBuf,
}

impl UsageLog {
    pub(crate) fn new(cache_dir: &Path) -> Self {
        Self {
            path: cache_dir.join(FILE_NAME),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Appends the lines under an exclusive lock, in one write. Blocking.
    pub(crate) fn append(&self, lines: &[Line]) -> std::io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::new();
        for line in lines {
            serde_json::to_writer(&mut bytes, line)?;
            bytes.push(b'\n');
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        file.lock()?;
        let written = file.write_all(&bytes).and_then(|()| file.flush());
        let unlocked = file.unlock();
        written.and(unlocked)
    }

    /// Appends what `ledger` spent, off the async executor; a failure is logged, never returned.
    pub(crate) async fn record(&self, ledger: &Ledger, context: &Context) {
        let lines = Line::of(ledger, context);
        if lines.is_empty() {
            return;
        }
        let log = self.clone();
        let written = tokio::task::spawn_blocking(move || log.append(&lines)).await;
        match written {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "the usage log could not be written"),
            Err(error) => tracing::warn!(%error, "the usage log task failed"),
        }
    }

    /// Every line, and the number of lines that could not be read. A missing log has no lines.
    /// Blocking.
    pub(crate) fn read(&self) -> std::io::Result<(Vec<Line>, usize)> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(error) => return Err(error),
        };
        let mut lines = Vec::new();
        let mut malformed = 0;
        for raw in text.lines().filter(|raw| !raw.trim().is_empty()) {
            match serde_json::from_str(raw) {
                Ok(line) => lines.push(line),
                Err(_) => malformed += 1,
            }
        }
        Ok((lines, malformed))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::semantic::usage::Reported;

    fn context() -> Context {
        Context {
            at: "2026-12-18T10:00:00Z".into(),
            command: "mcp".into(),
            tool: Some("zotero_semantic_search".into()),
        }
    }

    fn search_key(kind: Kind, endpoint: &str, model: &str) -> Key {
        Key {
            profile: Some("hybrid".into()),
            index: Some("main".into()),
            kind,
            endpoint: endpoint.into(),
            model: model.into(),
            ..Key::default()
        }
    }

    #[test]
    fn lines_carry_quantities_and_provider_costs_only() {
        let mut ledger = Ledger::default();
        let embedding = search_key(Kind::Embedding, "qwen3", "qwen3-embedding:0.6b");
        ledger.record(
            embedding.clone(),
            &Tally::of(
                Kind::Embedding,
                &Reported {
                    input_tokens: Some(14),
                    ..Reported::default()
                },
            ),
        );
        ledger.record(search_key(Kind::Rerank, "bge", "bge-reranker"), &Tally::of(Kind::Rerank, &Reported::default()));
        let lines = Line::of(&ledger, &context());
        assert_eq!(
            serde_json::to_value(&lines).expect("json"),
            json!([
                {"at": "2026-12-18T10:00:00Z", "command": "mcp", "tool": "zotero_semantic_search", "profile": "hybrid",
                 "index": "main", "kind": "embedding", "endpoint": "qwen3", "model": "qwen3-embedding:0.6b",
                 "requests": 1, "tokens": 14, "cost": null},
                {"at": "2026-12-18T10:00:00Z", "command": "mcp", "tool": "zotero_semantic_search", "profile": "hybrid",
                 "index": "main", "kind": "rerank", "endpoint": "bge", "model": "bge-reranker",
                 "requests": 1, "tokens": null, "searches": 1, "unreported": 1, "cost": null},
            ])
        );
        let (key, tally) = lines[0].entry();
        assert_eq!(key, embedding);
        assert_eq!(tally.priced.input_tokens, 14);
    }

    #[test]
    fn provider_costs_get_their_own_line_and_round_trip() {
        let key = Key {
            index: Some("main".into()),
            kind: Kind::Enrichment,
            endpoint: "enrichment".into(),
            model: "gemma".into(),
            ..Key::default()
        };
        let mut tally = Tally::of(
            Kind::Enrichment,
            &Reported {
                input_tokens: Some(100),
                cached_input_tokens: Some(60),
                cache_write_tokens: Some(30),
                output_tokens: Some(10),
                ..Reported::default()
            },
        );
        tally.add(&Tally::of(
            Kind::Enrichment,
            &Reported {
                input_tokens: Some(50),
                output_tokens: Some(5),
                cost: Some(0.25),
                ..Reported::default()
            },
        ));
        let mut ledger = Ledger::default();
        ledger.record(key, &tally);
        let lines = Line::of(&ledger, &context());
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].input_tokens, lines[0].cost), (Some(Some(100)), None));
        assert_eq!((lines[0].cached_input_tokens, lines[0].cache_write_tokens), (60, 30));
        assert_eq!(
            (lines[1].cached_input_tokens, serde_json::to_value(&lines[1]).expect("json").get("cached_input_tokens")),
            (0, None),
            "no cached tokens, no field"
        );
        assert_eq!((lines[1].output_tokens, lines[1].cost), (Some(Some(5)), Some(0.25)));
        let mut summed = Ledger::default();
        for line in &lines {
            let (key, tally) = line.entry();
            summed.record(key, &tally);
        }
        assert_eq!(summed, ledger);
        let older: Line = serde_json::from_value(json!({"at": "2026-01-01T00:00:00Z", "command": "sync",
            "kind": "enrichment", "endpoint": "enrichment", "model": "gemma", "requests": 1,
            "input_tokens": 100, "output_tokens": 10, "cost": null}))
        .expect("a line written before cached tokens were recorded");
        assert_eq!(older.entry().1.priced.cached_input_tokens, 0);
    }

    #[test]
    fn the_log_appends_and_reads_back_skipping_malformed_lines() {
        let dir = tempfile::tempdir().expect("dir");
        let log = UsageLog::new(&dir.path().join("cache"));
        assert_eq!(log.read().expect("missing log").0, Vec::new());
        let mut ledger = Ledger::default();
        ledger.record(search_key(Kind::Embedding, "qwen3", "m"), &Tally::of(Kind::Embedding, &Reported::default()));
        let lines = Line::of(&ledger, &context());
        log.append(&lines).expect("appends");
        log.append(&lines).expect("appends again");
        let mut file = std::fs::OpenOptions::new().append(true).open(log.path()).expect("open");
        writeln!(file, "not json").expect("writes");
        let (read, malformed) = log.read().expect("reads");
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].entry(), lines[0].entry());
        assert_eq!(malformed, 1);
    }

    #[tokio::test]
    async fn an_unwritable_log_is_only_a_warning() {
        let dir = tempfile::tempdir().expect("dir");
        // The cache directory is a file, so the log cannot be created.
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, b"").expect("writes");
        let mut ledger = Ledger::default();
        ledger.record(search_key(Kind::Embedding, "qwen3", "m"), &Tally::of(Kind::Embedding, &Reported::default()));
        UsageLog::new(&blocked).record(&ledger, &context()).await;
    }
}
