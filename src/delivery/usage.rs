//! Spend reports: what a run requested from model providers, grouped by the embedding hierarchy
//! (index › vector › endpoint, enrichment per index) or the retrieval hierarchy (profile ›
//! endpoint or reranker), and `laboro usage`, which sums the usage log the same ways.

use std::collections::BTreeMap;

use comfy_table::{CellAlignment, Table, presets::UTF8_FULL_CONDENSED};
use serde::Serialize;

use super::output::{Stream, key_values, title};
use crate::semantic::usage::{Key, Kind, Ledger, PriceBook, Quantities, Tally, UsageReport};
use crate::semantic::usage_log::Line;
use crate::text::safe_text;

/// One row of a spend report: a group (an index, a profile) or one endpoint's usage in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    /// 0 for groups, 1 for their entries.
    pub(crate) depth: usize,
    pub(crate) label: String,
    /// `None` for groups and totals.
    pub(crate) kind: Option<Kind>,
    /// Empty for groups.
    pub(crate) requests: String,
    pub(crate) tokens: String,
    pub(crate) cost: String,
}

/// The tokens (and searches) of one endpoint's usage: `1234`, `1234 + 700 image`, `800 in, 52 out`,
/// `800 in (600 cached), 52 out`, `3 searches, 1200 tokens`; counts some responses did not report are marked `+ unknown`.
pub(crate) fn tokens_text(kind: Kind, total: &Quantities) -> String {
    let all_unknown = total.requests > 0 && total.unreported >= total.requests;
    let count = |count: u64| {
        if all_unknown {
            "unknown".to_owned()
        } else if total.unreported > 0 {
            format!("{} + unknown", crate::format::count(count))
        } else {
            crate::format::count(count)
        }
    };
    match kind {
        Kind::Embedding if total.image_tokens > 0 && total.input_tokens == 0 => {
            format!("{} image", count(total.image_tokens))
        }
        Kind::Embedding if total.image_tokens > 0 => {
            format!("{} + {} image", count(total.input_tokens), crate::format::count(total.image_tokens))
        }
        Kind::Embedding => count(total.input_tokens),
        Kind::Enrichment => format!(
            "{}{}, {} out",
            count(total.input_tokens),
            input_suffix(total.cached_input_tokens, total.cache_write_tokens),
            count(total.output_tokens)
        ),
        Kind::Rerank if all_unknown => searches(total.searches),
        Kind::Rerank => format!("{}, {} tokens", searches(total.searches), count(total.input_tokens)),
    }
}

/// What follows a prompt token count: ` in`, with its cached and written parts when there are any
/// (` in (12K cached)`).
pub(crate) fn input_suffix(cached: u64, written: u64) -> String {
    let parts: Vec<String> = [(cached, "cached"), (written, "written")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, label)| format!("{} {label}", crate::format::count(count)))
        .collect();
    if parts.is_empty() {
        " in".to_owned()
    } else {
        format!(" in ({})", parts.join(", "))
    }
}

fn searches(count: u64) -> String {
    if count == 1 {
        "1 search".to_owned()
    } else {
        format!("{} searches", crate::format::count(count))
    }
}

/// A cost cell, marked when some of it was reported by the provider.
fn cost_text(cost: Option<f64>, tally: &Tally) -> String {
    let text = crate::format::usd(cost);
    if tally.has_reported_cost() && cost.is_some() {
        format!("{text} (reported)")
    } else {
        text
    }
}

fn entry_row(label: String, key: &Key, tally: &Tally, prices: &PriceBook) -> Row {
    let total = tally.total();
    Row {
        depth: 1,
        label,
        kind: Some(key.kind),
        requests: crate::format::count(total.requests),
        tokens: tokens_text(key.kind, &total),
        cost: cost_text(prices.cost(key, tally), tally),
    }
}

fn group_row(label: String, entries: &[(&Key, &Tally)], prices: &PriceBook) -> Row {
    let cost: Option<f64> = entries.iter().map(|(key, tally)| prices.cost(key, tally)).sum();
    Row {
        depth: 0,
        label,
        kind: None,
        requests: String::new(),
        tokens: String::new(),
        cost: crate::format::usd(cost),
    }
}

/// The rows of `entries` grouped by `group`, each entry labelled by `label`, then a total row.
fn grouped(
    ledger: &Ledger,
    prices: &PriceBook,
    group: impl Fn(&Key) -> String,
    label: impl Fn(&Key) -> String,
) -> Vec<Row> {
    let mut groups: BTreeMap<String, Vec<(&Key, &Tally)>> = BTreeMap::new();
    for (key, tally) in &ledger.entries {
        groups.entry(group(key)).or_default().push((key, tally));
    }
    // Embedding entries first, then enrichment, then the reranker.
    for entries in groups.values_mut() {
        entries.sort_by_key(|(key, _)| key.kind);
    }
    let mut rows = Vec::new();
    for (name, entries) in &groups {
        rows.push(group_row(safe_text(name), entries, prices));
        rows.extend(entries.iter().map(|(key, tally)| entry_row(label(key), key, tally, prices)));
    }
    if groups.len() > 1 {
        let all: Vec<(&Key, &Tally)> = ledger.entries.iter().collect();
        rows.push(group_row("total".to_owned(), &all, prices));
    }
    rows
}

/// Indexing spend: index › vector › endpoint, enrichment per index.
pub(crate) fn indexing_rows(ledger: &Ledger, prices: &PriceBook) -> Vec<Row> {
    grouped(
        ledger,
        prices,
        |key| key.index.clone().unwrap_or_else(|| "other".to_owned()),
        |key| match (key.kind, &key.vector) {
            (Kind::Enrichment, Some(target)) => format!("enrichment {target} › {}", safe_text(&key.model)),
            (Kind::Enrichment, None) => format!("enrichment › {}", safe_text(&key.model)),
            (_, Some(vector)) => format!("{vector} › {}", key.endpoint),
            (_, None) => key.endpoint.clone(),
        },
    )
}

/// Search spend: profile › endpoint or reranker.
pub(crate) fn search_rows(ledger: &Ledger, prices: &PriceBook) -> Vec<Row> {
    grouped(
        ledger,
        prices,
        |key| key.profile.clone().unwrap_or_default(),
        |key| match key.kind {
            Kind::Rerank => format!("rerank › {}", key.endpoint),
            Kind::Embedding | Kind::Enrichment => format!("query › {}", key.endpoint),
        },
    )
}

/// The ledger summed per endpoint, whatever it was used for.
pub(crate) fn by_endpoint(ledger: &Ledger) -> Ledger {
    let mut endpoints = Ledger::default();
    for (key, tally) in &ledger.entries {
        let endpoint = Key {
            kind: key.kind,
            endpoint: key.endpoint.clone(),
            model: key.model.clone(),
            ..Key::default()
        };
        endpoints.record(endpoint, tally);
    }
    endpoints
}

/// `embedding › qwen3 (qwen3-embedding:0.6b)`; enrichment endpoints are `[models.NAME]`.
fn endpoint_label(key: &Key) -> String {
    format!("{} › {} ({})", key.kind.as_str(), key.endpoint, safe_text(&key.model))
}

/// Endpoint totals: one row per endpoint and model.
pub(crate) fn endpoint_rows(ledger: &Ledger, prices: &PriceBook) -> Vec<Row> {
    let endpoints = by_endpoint(ledger);
    let mut rows: Vec<Row> = endpoints
        .entries
        .iter()
        .map(|(key, tally)| Row {
            depth: 0,
            ..entry_row(endpoint_label(key), key, tally, prices)
        })
        .collect();
    if rows.len() > 1 {
        let all: Vec<(&Key, &Tally)> = endpoints.entries.iter().collect();
        rows.push(group_row("total".to_owned(), &all, prices));
    }
    rows
}

/// A table of rows under a title, entries indented below their group.
pub(crate) fn table(title: &str, rows: &[Row]) -> String {
    let mut table = Table::new();
    table.load_style(UTF8_FULL_CONDENSED.with_rounded_corners());
    table.set_header(vec![title, "requests", "tokens", "cost"]);
    for row in rows {
        let label = format!("{}{}", "  ".repeat(row.depth), row.label);
        table.add_row(vec![label, row.requests.clone(), row.tokens.clone(), row.cost.clone()]);
    }
    for column in 1..4 {
        if let Some(column) = table.column_mut(column) {
            column.set_cell_alignment(CellAlignment::Right);
        }
    }
    table.to_string()
}

/// One line per entry, `prefix group › entry: N requests, tokens, cost`, for non-terminal output.
pub(crate) fn lines(prefix: &str, rows: &[Row]) -> String {
    let mut out = String::new();
    let mut group = String::new();
    for row in rows {
        let Some(kind) = row.kind else {
            group.clone_from(&row.label);
            if row.label == "total" {
                out.push_str(&format!("{prefix}total: {}\n", row.cost));
            }
            continue;
        };
        let label = if row.depth == 0 {
            row.label.clone()
        } else {
            format!("{group} › {}", row.label)
        };
        let tokens = match kind {
            Kind::Rerank => row.tokens.clone(),
            Kind::Embedding | Kind::Enrichment => format!("{} tokens", row.tokens),
        };
        let requests = if row.requests == "1" {
            "request"
        } else {
            "requests"
        };
        out.push_str(&format!("{prefix}{label}: {} {requests}, {tokens}, {}\n", row.requests, row.cost));
    }
    out
}

/// `laboro usage --json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct UsageSummary {
    pub(crate) log: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) since: Option<String>,
    /// Lines summed.
    pub(crate) lines: usize,
    /// Lines that could not be read.
    pub(crate) malformed: usize,
    /// `sync` and `rebuild`: by index, vector and endpoint.
    pub(crate) indexing: UsageReport,
    /// `search`, `eval` and MCP calls: by profile and endpoint.
    pub(crate) searching: UsageReport,
    /// Everything, by endpoint.
    pub(crate) endpoints: UsageReport,
}

/// The ledgers of the log lines: indexing (no profile) and searching (a profile).
pub(crate) fn sum_lines(lines: &[Line]) -> (Ledger, Ledger) {
    let (mut indexing, mut searching) = (Ledger::default(), Ledger::default());
    for line in lines {
        let (key, tally) = line.entry();
        if key.profile.is_some() {
            searching.record(key, &tally);
        } else {
            indexing.record(key, &tally);
        }
    }
    (indexing, searching)
}

impl UsageSummary {
    pub(crate) fn text(&self, indexing: &Ledger, searching: &Ledger, prices: &PriceBook) -> String {
        let mut scope = Vec::new();
        if let Some(since) = &self.since {
            scope.push(format!("since {since}"));
        }
        let mut out = format!(
            "{}\n{}",
            title("laboro usage", Stream::Stdout),
            key_values(
                &[
                    ("log", safe_text(&self.log)),
                    (
                        "lines",
                        format!(
                            "{} ({} unreadable)",
                            crate::format::count(self.lines as u64),
                            crate::format::count(self.malformed as u64)
                        ),
                    ),
                    (
                        "scope",
                        if scope.is_empty() {
                            "everything".to_owned()
                        } else {
                            scope.join(", ")
                        }
                    ),
                    ("prices", "configured prices, in US dollars".to_owned()),
                ],
                Stream::Stdout,
            )
        );
        if self.lines == 0 {
            out.push_str("\nNothing recorded.\n");
            return out;
        }
        for (title, rows) in
            [("indexing", indexing_rows(indexing, prices)), ("searching", search_rows(searching, prices))]
        {
            if !rows.is_empty() {
                out.push('\n');
                out.push_str(&table(title, &rows));
                out.push('\n');
            }
        }
        let mut all = indexing.clone();
        all.merge(searching);
        out.push('\n');
        out.push_str(&table("endpoints", &endpoint_rows(&all, prices)));
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::usage::{Prices, Reported};

    fn prices() -> PriceBook {
        PriceBook {
            prices: BTreeMap::from([(
                (Kind::Embedding, "qwen3".to_owned()),
                (
                    "qwen3-embedding:0.6b".to_owned(),
                    Prices {
                        per_million_input_tokens: Some(0.02),
                        ..Prices::default()
                    },
                ),
            )]),
        }
    }

    fn tokens(count: u64) -> Tally {
        Tally::of(
            Kind::Embedding,
            &Reported {
                input_tokens: Some(count),
                ..Reported::default()
            },
        )
    }

    fn indexing() -> Ledger {
        let mut ledger = Ledger::default();
        let key = |vector: &str| Key {
            index: Some("main".into()),
            vector: Some(vector.into()),
            kind: Kind::Embedding,
            endpoint: "qwen3".into(),
            model: "qwen3-embedding:0.6b".into(),
            ..Key::default()
        };
        ledger.record(key("body"), &tokens(120_000));
        ledger.record(key("paper"), &tokens(800));
        ledger.record(
            Key {
                index: Some("main".into()),
                vector: Some("context".into()),
                kind: Kind::Enrichment,
                endpoint: "local".into(),
                model: "gemma4:e2b".into(),
                ..Key::default()
            },
            &Tally::of(
                Kind::Enrichment,
                &Reported {
                    input_tokens: Some(900),
                    output_tokens: Some(40),
                    ..Reported::default()
                },
            ),
        );
        ledger
    }

    #[test]
    fn indexing_is_grouped_by_index_then_vector_and_endpoint() {
        let rows = indexing_rows(&indexing(), &prices());
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["main", "body › qwen3", "paper › qwen3", "enrichment context › gemma4:e2b"]);
        assert_eq!(rows[0].cost, "unknown", "enrichment has no price");
        assert_eq!(rows[1].cost, "$0.0024");
        assert_eq!(rows[3].tokens, "900 in, 40 out");
        let text = lines("index: spent ", &rows);
        assert!(text.contains("index: spent main › body › qwen3: 1 request, 120K tokens, $0.0024\n"), "{text}");
        let table = table("spent", &rows);
        assert!(table.contains("  body › qwen3"), "{table}");
        let endpoints: Vec<String> = endpoint_rows(&indexing(), &prices()).into_iter().map(|row| row.label).collect();
        assert!(endpoints.contains(&"enrichment › local (gemma4:e2b)".to_owned()), "{endpoints:?}");
    }

    #[test]
    fn search_spend_and_endpoint_totals() {
        let mut ledger = Ledger::default();
        for profile in ["hybrid", "reranked"] {
            ledger.record(
                Key {
                    profile: Some(profile.into()),
                    index: Some("main".into()),
                    kind: Kind::Embedding,
                    endpoint: "qwen3".into(),
                    model: "qwen3-embedding:0.6b".into(),
                    ..Key::default()
                },
                &tokens(14),
            );
        }
        ledger.record(
            Key {
                profile: Some("reranked".into()),
                index: Some("main".into()),
                kind: Kind::Rerank,
                endpoint: "bge".into(),
                model: "bge-reranker".into(),
                ..Key::default()
            },
            &Tally::of(Kind::Rerank, &Reported::default()),
        );
        let rows = search_rows(&ledger, &prices());
        let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["hybrid", "query › qwen3", "reranked", "query › qwen3", "rerank › bge", "total"]);
        assert_eq!(rows[4].tokens, "1 search");
        assert_eq!(rows[5].cost, "unknown", "the reranker has no price");
        let endpoints = endpoint_rows(&ledger, &prices());
        assert_eq!(endpoints[0].label, "embedding › qwen3 (qwen3-embedding:0.6b)");
        assert_eq!(endpoints[0].tokens, "28");
    }

    #[test]
    fn unknown_and_image_tokens_are_marked() {
        let mut tally = tokens(10);
        tally.add(&Tally::of(Kind::Embedding, &Reported::default()));
        assert_eq!(tokens_text(Kind::Embedding, &tally.total()), "10 + unknown");
        let unknown = Tally::of(Kind::Embedding, &Reported::default());
        assert_eq!(tokens_text(Kind::Embedding, &unknown.total()), "unknown");
        let images = || {
            Tally::of(
                Kind::Embedding,
                &Reported {
                    input_tokens: Some(700),
                    ..Reported::default()
                }
                .as_images(),
            )
        };
        assert_eq!(tokens_text(Kind::Embedding, &images().total()), "700 image");
        let mut both = tokens(10);
        both.add(&images());
        assert_eq!(tokens_text(Kind::Embedding, &both.total()), "10 + 700 image");
    }

    #[test]
    fn cached_prompt_tokens_are_shown_when_there_are_any() {
        let chat = |cached: Option<u64>, written: Option<u64>| {
            Tally::of(
                Kind::Enrichment,
                &Reported {
                    input_tokens: Some(47_900),
                    cached_input_tokens: cached,
                    cache_write_tokens: written,
                    output_tokens: Some(15_500),
                    ..Reported::default()
                },
            )
            .total()
        };
        assert_eq!(tokens_text(Kind::Enrichment, &chat(Some(12_000), None)), "47.9K in (12K cached), 15.5K out");
        assert_eq!(
            tokens_text(Kind::Enrichment, &chat(Some(12_000), Some(3_000))),
            "47.9K in (12K cached, 3K written), 15.5K out"
        );
        assert_eq!(tokens_text(Kind::Enrichment, &chat(Some(0), None)), "47.9K in, 15.5K out");
    }
}
