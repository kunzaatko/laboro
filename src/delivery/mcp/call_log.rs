//! The opt-in MCP call log (`[mcp].log_calls`, `laboro mcp --log-calls`): one JSON object per
//! tool call or resource read in `<cache_dir>/mcp-calls.jsonl`, with what the agent asked for and
//! what it received, for reviewing how the tools serve an agent.
//!
//! Lines are serialised with `serde_json`, arguments and results as nested objects, and appended
//! through a `tracing-appender` non-blocking file writer, so handlers never wait on file I/O.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};

/// The log's file name in the cache directory.
pub(crate) const FILE: &str = "mcp-calls.jsonl";

/// An open call log. Dropping it flushes the lines still queued.
pub(crate) struct CallLog {
    writer: Mutex<NonBlocking>,
    _guard: WorkerGuard,
    /// The session of calls that carry no `mcp-session-id` (stdio): one per server process.
    run: String,
    sequence: Mutex<HashMap<String, u64>>,
}

/// What one call asked for and returned.
pub(crate) struct Call<'a> {
    /// The HTTP session, when the call came over HTTP.
    pub(crate) session: Option<&'a str>,
    /// `tool` or `resource`.
    pub(crate) kind: &'static str,
    /// The tool's name or the resource's URI.
    pub(crate) name: &'a str,
    pub(crate) arguments: &'a Value,
    pub(crate) duration: Duration,
    /// The result as sent (a tool result or resource contents), or the protocol error.
    pub(crate) result: &'a Value,
    pub(crate) is_error: bool,
}

impl CallLog {
    /// Opens (or creates) `<cache_dir>/mcp-calls.jsonl` for appending.
    pub(crate) fn open(cache_dir: &Path) -> anyhow::Result<Self> {
        let (prefix, suffix) = FILE.rsplit_once('.').unwrap_or((FILE, ""));
        let appender = RollingFileAppender::builder()
            .rotation(Rotation::NEVER)
            .filename_prefix(prefix)
            .filename_suffix(suffix)
            .build(cache_dir)?;
        let (writer, guard) = tracing_appender::non_blocking(appender);
        Ok(Self {
            writer: Mutex::new(writer),
            _guard: guard,
            run: uuid::Uuid::new_v4().to_string(),
            sequence: Mutex::new(HashMap::new()),
        })
    }

    /// Appends one line for `call`. `tokens` is an estimate: bytes / 4.
    pub(crate) fn record(&self, call: &Call<'_>) {
        let session = call.session.unwrap_or(&self.run);
        let seq = {
            let mut sequence = self.sequence.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let next = sequence.entry(session.to_owned()).or_default();
            *next += 1;
            *next
        };
        let bytes = call.result.to_string().len();
        let line = Line {
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            session,
            seq,
            kind: call.kind,
            name: call.name,
            arguments: call.arguments,
            duration_ms: u64::try_from(call.duration.as_millis()).unwrap_or(u64::MAX),
            is_error: call.is_error,
            content: call.result.get("content").or_else(|| call.result.get("contents")).unwrap_or(call.result),
            structured: call.result.get("structuredContent"),
            bytes,
            tokens: bytes / 4,
        };
        let Ok(mut text) = serde_json::to_vec(&line) else {
            return;
        };
        text.push(b'\n');
        let mut writer = self.writer.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Err(error) = writer.write_all(&text) {
            tracing::debug!("call log line not written: {error}");
        }
    }
}

/// One line of the log.
#[derive(Serialize)]
struct Line<'a> {
    timestamp: String,
    session: &'a str,
    seq: u64,
    kind: &'a str,
    name: &'a str,
    arguments: &'a Value,
    duration_ms: u64,
    is_error: bool,
    /// The result as the model receives it: a tool's `content` or a resource's `contents`.
    content: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    structured: Option<&'a Value>,
    bytes: usize,
    tokens: usize,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn lines(dir: &Path) -> Vec<Value> {
        let text = std::fs::read_to_string(dir.join(FILE)).expect("log");
        text.lines().map(|line| serde_json::from_str(line).expect("json line")).collect()
    }

    #[test]
    fn each_call_appends_one_json_line_numbered_per_session() {
        let dir = tempfile::tempdir().expect("dir");
        let result =
            json!({"content": [{"type": "text", "text": "hi"}], "structuredContent": {"n": 1}, "isError": false});
        let arguments = json!({"query": "q"});
        let call = |session, name| Call {
            session,
            kind: "tool",
            name,
            arguments: &arguments,
            duration: Duration::from_millis(12),
            result: &result,
            is_error: false,
        };
        let log = CallLog::open(dir.path()).expect("open");
        log.record(&call(None, "zotero_search_items"));
        log.record(&call(None, "zotero_get_items"));
        log.record(&call(Some("http-1"), "zotero_get_items"));
        drop(log);

        let lines = lines(dir.path());
        assert_eq!(lines.len(), 3);
        let first = &lines[0];
        assert_eq!(first["name"], "zotero_search_items");
        assert_eq!(first["seq"], 1);
        assert_eq!(lines[1]["seq"], 2);
        assert_eq!(lines[1]["session"], first["session"], "stdio calls share the run's session");
        assert_eq!((lines[2]["session"].as_str(), lines[2]["seq"].as_u64()), (Some("http-1"), Some(1)));
        assert_eq!(first["arguments"], json!({"query": "q"}));
        assert_eq!(first["content"], json!([{"type": "text", "text": "hi"}]));
        assert_eq!(first["structured"], json!({"n": 1}));
        assert_eq!(first["duration_ms"], 12);
        assert_eq!(first["tokens"].as_u64(), first["bytes"].as_u64().map(|bytes| bytes / 4));
        assert!(first["timestamp"].is_string());
    }

    #[test]
    fn a_reopened_log_appends() {
        let dir = tempfile::tempdir().expect("dir");
        let result = json!({"contents": []});
        for _ in 0..2 {
            let log = CallLog::open(dir.path()).expect("open");
            log.record(&Call {
                session: None,
                kind: "resource",
                name: "laboro://docs",
                arguments: &Value::Null,
                duration: Duration::ZERO,
                result: &result,
                is_error: false,
            });
        }
        let lines = lines(dir.path());
        assert_eq!(lines.len(), 2);
        assert_ne!(lines[0]["session"], lines[1]["session"], "each server run is its own session");
        assert_eq!(lines[1]["structured"], Value::Null);
    }
}
