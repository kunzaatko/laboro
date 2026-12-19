//! `index eval`: measures retrieval quality of one or more retrieval profiles for a hand-written
//! query file.
//!
//! Each query runs through [`Searcher::search`], the path `zotero_semantic_search` uses, with the
//! default filters (so bibliography chunks are excluded), once per profile. Parsing, matching and
//! the metrics are pure functions; only [`run`] performs I/O. Nothing is written and no lock is
//! taken.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::semantic::profiles::Level;
use crate::semantic::progress::{Progress, TargetWeight};
use crate::semantic::search::{SearchError, SearchHit, Searcher, SemanticFilters};
use crate::semantic::usage::{Kind, Ledger, PriceBook};
use crate::text::safe_text;

/// Hits retrieved per query unless `--limit` says otherwise.
pub(crate) const DEFAULT_LIMIT: u64 = 20;

/// Query text longer than this is shortened in the table.
const TABLE_TEXT_CHARS: usize = 60;

#[derive(Debug, thiserror::Error)]
pub(crate) enum EvalError {
    #[error("invalid query file: {0}")]
    Invalid(String),
    #[error("looking up the parent items of the queries' attachments failed: {0}")]
    Parents(#[source] SearchError),
    #[error("search failed for query {index} with profile {profile:?}: {source}")]
    Search {
        index: usize,
        profile: String,
        #[source]
        source: SearchError,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryFile {
    #[serde(default)]
    query: Vec<RawQuery>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuery {
    text: String,
    #[serde(default)]
    item_key: Option<String>,
    #[serde(default)]
    attachment_key: Option<String>,
    /// Acceptable 1-based pages.
    #[serde(default)]
    pages: Vec<u64>,
    #[serde(default)]
    contains: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    /// `false`: the library holds no answer, and the query names no relevant item.
    #[serde(default = "answerable")]
    answer: bool,
}

const fn answerable() -> bool {
    true
}

/// One validated query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) text: String,
    pub(crate) item_key: Option<String>,
    pub(crate) attachment_key: Option<String>,
    /// The parent item of `attachment_key`, looked up in the index before the queries run, so
    /// that document hits can match a query that names only an attachment.
    pub(crate) parent_item: Option<String>,
    pub(crate) pages: Vec<u64>,
    /// Whitespace-normalised and lowercased.
    pub(crate) contains: Option<String>,
    pub(crate) kind: Option<String>,
    /// Whether the library holds an answer; an unanswerable query is right to return nothing.
    pub(crate) answerable: bool,
}

/// Lowercases and collapses whitespace, for the `contains` comparison.
fn normalise(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Parses and validates a query file. Errors name the 1-based query position.
pub(crate) fn parse_queries(text: &str) -> Result<Vec<Query>, EvalError> {
    let file: QueryFile = toml::from_str(text).map_err(|error| EvalError::Invalid(error.message().to_owned()))?;
    if file.query.is_empty() {
        return Err(EvalError::Invalid("the file has no [[query]] tables".into()));
    }
    file.query
        .into_iter()
        .enumerate()
        .map(|(position, raw)| {
            let invalid = |message: &str| EvalError::Invalid(format!("query {}: {message}", position + 1));
            let non_empty = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
            let (item_key, attachment_key) = (non_empty(raw.item_key), non_empty(raw.attachment_key));
            if raw.text.trim().is_empty() {
                return Err(invalid("`text` must not be empty"));
            }
            if !raw.answer {
                if item_key.is_some() || attachment_key.is_some() || !raw.pages.is_empty() || raw.contains.is_some() {
                    return Err(invalid(
                        "`answer = false` names no relevant item: drop `item_key`, `attachment_key`, `pages` and \
                         `contains`",
                    ));
                }
                return Ok(Query {
                    text: raw.text,
                    item_key: None,
                    attachment_key: None,
                    parent_item: None,
                    pages: Vec::new(),
                    contains: None,
                    kind: non_empty(raw.kind),
                    answerable: false,
                });
            }
            if item_key.is_none() && attachment_key.is_none() {
                return Err(invalid("needs `item_key` or `attachment_key`"));
            }
            if raw.pages.is_empty() || raw.pages.contains(&0) {
                return Err(invalid("`pages` must list 1-based page numbers"));
            }
            Ok(Query {
                text: raw.text,
                item_key,
                attachment_key,
                parent_item: None,
                pages: raw.pages,
                contains: non_empty(raw.contains).map(|text| normalise(&text)),
                kind: non_empty(raw.kind),
                answerable: true,
            })
        })
        .collect()
}

/// Whether `hit` is a correct answer; nothing is for an unanswerable query. A chunk, element or page
/// hit needs the expected item or attachment (every key the query names), a page in `pages`, and
/// `contains` in its text when given: a chunk's text, a page's Markdown, or for an element its
/// content, its description and the text of the chunk holding it (`text`, which [`run`] fills in
/// from the index). A document hit needs the expected item, or the parent item of the expected
/// attachment.
pub(crate) fn is_match(query: &Query, hit: &SearchHit) -> bool {
    if !query.answerable {
        return false;
    }
    if hit.level == Level::Document {
        return query.item_key.as_deref().or(query.parent_item.as_deref()) == Some(hit.item_key.as_str());
    }
    let element = hit.element.iter().flat_map(|element| [Some(&element.content), element.description.as_ref()]);
    let mut texts = hit.text.iter().chain(element.flatten());
    query.item_key.as_deref().is_none_or(|key| key == hit.item_key)
        && query.attachment_key.as_deref().is_none_or(|key| hit.attachment_key.as_deref() == Some(key))
        && hit.pages.iter().any(|page| query.pages.contains(page))
        && query.contains.as_deref().is_none_or(|needle| texts.any(|text| normalise(text).contains(needle)))
}

/// The 1-based position of the first matching hit.
pub(crate) fn first_rank(query: &Query, hits: &[SearchHit]) -> Option<usize> {
    hits.iter().position(|hit| is_match(query, hit)).map(|position| position + 1)
}

/// The outcome of one query.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct QueryResult {
    /// 1-based position in the file.
    pub(crate) index: usize,
    pub(crate) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<String>,
    /// `false` for a query the library holds no answer to.
    #[serde(skip_serializing_if = "is_true")]
    pub(crate) answer: bool,
    /// Hits returned; fewer than the limit, or none, when a relevance threshold dropped some.
    pub(crate) hits: usize,
    /// Rank of the first matching hit; absent when nothing within the limit matched.
    pub(crate) rank: Option<usize>,
    /// Wall time of the search, in milliseconds.
    pub(crate) latency_ms: f64,
}

const fn is_true(value: &bool) -> bool {
    *value
}

/// Fraction of queries found at or above each cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Recall {
    #[serde(rename = "@1")]
    pub(crate) at_1: f64,
    #[serde(rename = "@5")]
    pub(crate) at_5: f64,
    #[serde(rename = "@10")]
    pub(crate) at_10: f64,
    #[serde(rename = "@20")]
    pub(crate) at_20: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct KindRecall {
    pub(crate) queries: usize,
    #[serde(rename = "recall@10")]
    pub(crate) recall_at_10: f64,
}

/// Search wall time over the queries, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Latency {
    pub(crate) mean_ms: f64,
    pub(crate) p95_ms: f64,
}

/// How often a profile returned nothing: a miss for an answerable query, a correct abstention for
/// an unanswerable one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Empty {
    /// Queries the library holds an answer to.
    pub(crate) answerable: usize,
    /// Answerable queries that returned no hits.
    pub(crate) answerable_empty: usize,
    /// Queries marked `answer = false`.
    pub(crate) unanswerable: usize,
    /// Unanswerable queries that returned no hits.
    pub(crate) abstained: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Report {
    pub(crate) profile: String,
    pub(crate) limit: u64,
    /// Over answerable queries only, like MRR and nDCG.
    pub(crate) recall: Recall,
    pub(crate) mrr: f64,
    /// nDCG@10 with one relevant answer per query: `1 / log2(1 + rank)` within the top 10.
    #[serde(rename = "ndcg@10")]
    pub(crate) ndcg_at_10: f64,
    pub(crate) latency: Latency,
    pub(crate) empty: Empty,
    /// Only answerable queries with a `kind` are listed.
    pub(crate) by_kind: BTreeMap<String, KindRecall>,
    pub(crate) queries: Vec<QueryResult>,
    /// What the profile's searches requested from providers; reported by the caller, which knows
    /// the prices.
    #[serde(skip)]
    pub(crate) spent: Ledger,
}

fn fraction(count: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        count as f64 / total as f64
    }
}

fn found_within(results: &[&QueryResult], cutoff: usize) -> f64 {
    fraction(results.iter().filter(|result| result.rank.is_some_and(|rank| rank <= cutoff)).count(), results.len())
}

/// Mean and 95th percentile (nearest rank) of the latencies.
fn latency(queries: &[QueryResult]) -> Latency {
    let mut values: Vec<f64> = queries.iter().map(|result| result.latency_ms).collect();
    values.sort_by(f64::total_cmp);
    let p95 = values.len().saturating_mul(95).div_ceil(100).saturating_sub(1);
    Latency {
        mean_ms: values.iter().sum::<f64>() / values.len().max(1) as f64,
        p95_ms: values.get(p95).copied().unwrap_or_default(),
    }
}

/// Computes recall@1/5/10/20, MRR, nDCG@10 and recall@10 per kind over the answerable queries, the
/// empty results and the latency. A query without a rank is a miss at every cutoff and adds 0 to
/// MRR and nDCG.
pub(crate) fn summarize(queries: Vec<QueryResult>, profile: &str, limit: u64) -> Report {
    let all: Vec<&QueryResult> = queries.iter().filter(|result| result.answer).collect();
    let unanswerable = || queries.iter().filter(|result| !result.answer);
    let empty = Empty {
        answerable: all.len(),
        answerable_empty: all.iter().filter(|result| result.hits == 0).count(),
        unanswerable: unanswerable().count(),
        abstained: unanswerable().filter(|result| result.hits == 0).count(),
    };
    let total = all.len().max(1) as f64;
    // A float sum of nothing is -0.0; starting from 0.0 keeps an all-miss score at 0.0.
    let mrr = all.iter().filter_map(|result| result.rank).fold(0.0, |sum, rank| sum + 1.0 / rank as f64) / total;
    let ndcg_at_10 = all
        .iter()
        .filter_map(|result| result.rank.filter(|rank| *rank <= 10))
        .fold(0.0, |sum, rank| sum + 1.0 / (rank as f64 + 1.0).log2())
        / total;
    let mut grouped: BTreeMap<&str, Vec<&QueryResult>> = BTreeMap::new();
    for result in all.iter().copied() {
        if let Some(kind) = &result.kind {
            grouped.entry(kind).or_default().push(result);
        }
    }
    let by_kind = grouped
        .into_iter()
        .map(|(kind, results)| {
            (
                kind.to_owned(),
                KindRecall {
                    queries: results.len(),
                    recall_at_10: found_within(&results, 10),
                },
            )
        })
        .collect();
    Report {
        profile: profile.to_owned(),
        limit,
        recall: Recall {
            at_1: found_within(&all, 1),
            at_5: found_within(&all, 5),
            at_10: found_within(&all, 10),
            at_20: found_within(&all, 20),
        },
        mrr,
        ndcg_at_10,
        latency: latency(&queries),
        empty,
        by_kind,
        queries,
        spent: Ledger::default(),
    }
}

/// What a profile's searches spent: requests, query tokens (`None` when unreported), rerank
/// searches and cost (`None` when a price is missing).
fn spend(report: &Report, prices: &PriceBook) -> (u64, Option<u64>, u64, Option<f64>) {
    let (mut requests, mut tokens, mut searches, mut unknown) = (0, 0, 0, false);
    let mut cost = Some(0.0);
    for (key, tally) in &report.spent.entries {
        let total = tally.total();
        requests += total.requests;
        searches += total.searches;
        if key.kind == Kind::Embedding {
            tokens += total.input_tokens;
            unknown |= total.unreported > 0;
        }
        cost = cost.zip(prices.cost(key, tally)).map(|(sum, cost)| sum + cost);
    }
    (requests, (!unknown).then_some(tokens), searches, cost)
}

/// One table for the reports side by side: a row per query with each profile's rank, then a row
/// per metric with each profile's value, ending with what each profile's searches spent. The
/// reports cover the same queries.
pub(crate) fn table(reports: &[Report], prices: &PriceBook) -> String {
    let mut out = String::new();
    let Some(first) = reports.first() else {
        return out;
    };
    let spent: Vec<_> = reports.iter().map(|report| spend(report, prices)).collect();
    let costs: Vec<String> = spent.iter().map(|(.., cost)| crate::format::usd(*cost)).collect();
    let width = reports
        .iter()
        .map(|report| report.profile.chars().count())
        .chain(costs.iter().map(String::len))
        .max()
        .unwrap_or(0)
        .max(8);
    let header: String = reports.iter().map(|report| format!("  {:>width$}", safe_text(&report.profile))).collect();
    let _ = writeln!(out, "{:>3}  {:<12}{header}  query", "#", "kind");
    for (position, result) in first.queries.iter().enumerate() {
        let ranks: String = reports
            .iter()
            .map(|report| {
                let cell = match report.queries.get(position) {
                    Some(QueryResult {
                        rank: Some(rank),
                        ..
                    }) => rank.to_string(),
                    Some(result) if result.hits == 0 => "empty".to_owned(),
                    _ => "-".to_owned(),
                };
                format!("  {cell:>width$}")
            })
            .collect();
        let mut text: String = safe_text(&result.text).chars().take(TABLE_TEXT_CHARS).collect();
        if result.text.chars().count() > TABLE_TEXT_CHARS {
            text.push_str("...");
        }
        if !result.answer {
            text.insert_str(0, "[no answer] ");
        }
        let _ = writeln!(
            out,
            "{:>3}  {:<12}{ranks}  {text}",
            result.index,
            safe_text(result.kind.as_deref().unwrap_or(""))
        );
    }
    let unanswerable = match first.empty.unanswerable {
        0 => String::new(),
        count => format!(" unanswerable={count}"),
    };
    let _ = writeln!(out, "\nqueries={} limit={}{unanswerable}\n", first.queries.len(), first.limit);
    let kinds: std::collections::BTreeSet<&String> = reports.iter().flat_map(|report| report.by_kind.keys()).collect();
    let kind_labels: Vec<(String, &String)> = kinds
        .into_iter()
        .map(|kind| {
            let count = reports.iter().find_map(|report| report.by_kind.get(kind)).map_or(0, |stats| stats.queries);
            (format!("recall@10 {} ({count})", safe_text(kind)), kind)
        })
        .collect();
    let label_width = kind_labels.iter().map(|(label, _)| label.chars().count() + 1).max().unwrap_or(0).max(17);
    let _ = writeln!(out, "{:<label_width$}{header}", "metric");
    let mut row = |label: &str, value: &dyn Fn(&Report) -> String| {
        let values: String = reports.iter().map(|report| format!("  {:>width$}", value(report))).collect();
        let _ = writeln!(out, "{label:<label_width$}{values}");
    };
    row("recall@1", &|report| format!("{:.3}", report.recall.at_1));
    row("recall@5", &|report| format!("{:.3}", report.recall.at_5));
    row("recall@10", &|report| format!("{:.3}", report.recall.at_10));
    row("recall@20", &|report| format!("{:.3}", report.recall.at_20));
    row("mrr", &|report| format!("{:.3}", report.mrr));
    row("ndcg@10", &|report| format!("{:.3}", report.ndcg_at_10));
    row("empty answerable", &|report| format!("{}/{}", report.empty.answerable_empty, report.empty.answerable));
    if first.empty.unanswerable > 0 {
        row("abstained", &|report| format!("{}/{}", report.empty.abstained, report.empty.unanswerable));
    }
    row("latency mean", &|report| crate::format::millis(report.latency.mean_ms));
    row("latency p95", &|report| crate::format::millis(report.latency.p95_ms));
    for (label, kind) in &kind_labels {
        row(label, &|report| {
            report.by_kind.get(*kind).map_or_else(|| "-".to_owned(), |stats| format!("{:.3}", stats.recall_at_10))
        });
    }
    let position = |report: &Report| reports.iter().position(|other| std::ptr::eq(other, report)).unwrap_or(0);
    row("requests", &|report| crate::format::count(spent[position(report)].0));
    row("query tokens", &|report| spent[position(report)].1.map_or_else(|| "unknown".to_owned(), crate::format::count));
    if spent.iter().any(|(_, _, searches, _)| *searches > 0) {
        row("rerank searches", &|report| crate::format::count(spent[position(report)].2));
    }
    row("cost", &|report| costs[position(report)].clone());
    out
}

/// Runs every query through each profile with the default filters and summarizes the ranks, one
/// report per profile in the given order. Each (profile, query) pair is one `progress` target.
pub(crate) async fn run(
    searcher: &Searcher,
    queries: &[Query],
    limit: u64,
    profiles: &[String],
    progress: &dyn Progress,
) -> Result<Vec<Report>, EvalError> {
    let filters = SemanticFilters::default();
    let weights: Vec<TargetWeight> = (0..queries.len() * profiles.len()).map(TargetWeight::plain).collect();
    progress.planned(&weights);
    let attachments: Vec<String> = queries.iter().filter_map(|query| query.attachment_key.clone()).collect();
    let parents = searcher.attachment_parents(profiles, &attachments).await.map_err(EvalError::Parents)?;
    let queries: Vec<Query> = queries
        .iter()
        .map(|query| Query {
            parent_item: query.attachment_key.as_ref().and_then(|key| parents.get(key).cloned()),
            ..query.clone()
        })
        .collect();
    let mut reports = Vec::with_capacity(profiles.len());
    for (round, profile) in profiles.iter().enumerate() {
        let mut results = Vec::with_capacity(queries.len());
        let mut spent = Ledger::default();
        for (position, query) in queries.iter().enumerate() {
            let id = round * queries.len() + position;
            progress.started(id, &format!("{profile}: query {}: {}", position + 1, safe_text(&query.text)));
            let started = Instant::now();
            let searched = searcher.search(&query.text, limit, &filters, Some(profile)).await.map_err(|source| {
                EvalError::Search {
                    index: position + 1,
                    profile: profile.clone(),
                    source,
                }
            })?;
            let latency_ms = millis(started.elapsed());
            let mut hits = searched.hits;
            if hits.iter().any(|hit| hit.element.is_some()) {
                let chunks = searcher.element_chunks(profile, &hits).await.map_err(|source| EvalError::Search {
                    index: position + 1,
                    profile: profile.clone(),
                    source,
                })?;
                for hit in &mut hits {
                    let holder = hit.attachment_key.clone().zip(hit.element.as_ref().map(|e| e.chunk_ordinal));
                    if let Some(text) = holder.and_then(|pair| chunks.get(&pair)) {
                        hit.text = Some(text.clone());
                    }
                }
            }
            results.push(QueryResult {
                index: position + 1,
                text: query.text.clone(),
                kind: query.kind.clone(),
                answer: query.answerable,
                hits: hits.len(),
                rank: first_rank(query, &hits),
                latency_ms,
            });
            spent.merge(&searched.spent);
            progress.finished(id, true, None);
        }
        reports.push(Report {
            spent,
            ..summarize(results, profile, limit)
        });
    }
    Ok(reports)
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(item: &str, attachment: Option<&str>, pages: &[u64], text: &str) -> SearchHit {
        SearchHit {
            links: None,
            score: 0.5,
            level: Level::Chunk,
            item_key: item.to_owned(),
            title: None,
            creators: Vec::new(),
            year: None,
            item_type: None,
            abstract_note: None,
            attachment_key: attachment.map(str::to_owned),
            heading_path: Vec::new(),
            pages: pages.to_vec(),
            text: Some(text.to_owned()),
            element: None,
            resources: Vec::new(),
            section: None,
            attachments: Vec::new(),
            attachment_md5: None,
            references: Vec::new(),
        }
    }

    fn query(toml: &str) -> Query {
        parse_queries(toml).expect("valid").remove(0)
    }

    #[test]
    fn query_file_is_parsed_and_validated_with_the_query_position() {
        let queries = parse_queries(
            "[[query]]\ntext = \"a\"\nitem_key = \"K1\"\npages = [3, 4]\ncontains = \" Mean   VALUE \"\nkind = \"notation\"\n\
             [[query]]\ntext = \"b\"\nattachment_key = \"A1\"\npages = [1]\n",
        )
        .expect("valid");
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[0].contains.as_deref(), Some("mean value"));
        assert_eq!(queries[0].kind.as_deref(), Some("notation"));
        assert_eq!(queries[1].attachment_key.as_deref(), Some("A1"));

        for (toml, expected) in [
            ("[[query]]\ntext = \"a\"\npages = [1]\n", "query 1: needs `item_key` or `attachment_key`"),
            (
                "[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\n[[query]]\ntext = \"b\"\nitem_key = \"K\"\n",
                "query 2: `pages`",
            ),
            ("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [0]\n", "query 1: `pages`"),
            ("[[query]]\ntext = \" \"\nitem_key = \"K\"\npages = [1]\n", "query 1: `text`"),
            ("", "no [[query]]"),
            ("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\nfoo = 1\n", "unknown field"),
        ] {
            let error = parse_queries(toml).expect_err(toml).to_string();
            assert!(error.contains(expected), "{error} should contain {expected}");
        }
    }

    #[test]
    fn a_hit_matches_on_item_or_attachment_pages_and_contains() {
        let by_item = query("[[query]]\ntext = \"q\"\nitem_key = \"K1\"\npages = [3, 4]\n");
        assert!(is_match(&by_item, &hit("K1", None, &[4, 5], "x")), "pages intersect");
        assert!(!is_match(&by_item, &hit("K1", None, &[5], "x")), "wrong page");
        assert!(!is_match(&by_item, &hit("K2", None, &[3], "x")), "wrong item");

        let by_attachment = query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\n");
        assert!(is_match(&by_attachment, &hit("K9", Some("A1"), &[2], "x")));
        assert!(!is_match(&by_attachment, &hit("K9", Some("A2"), &[2], "x")));
        assert!(!is_match(&by_attachment, &hit("K9", None, &[2], "x")), "an old payload without a key");

        let both = query("[[query]]\ntext = \"q\"\nitem_key = \"K1\"\nattachment_key = \"A1\"\npages = [2]\n");
        assert!(!is_match(&both, &hit("K1", Some("A2"), &[2], "x")), "every named key must match");

        let contains =
            query("[[query]]\ntext = \"q\"\nitem_key = \"K1\"\npages = [2]\ncontains = \"Bernoulli  numbers\"\n");
        assert!(is_match(&contains, &hit("K1", None, &[2], "The BERNOULLI\nnumbers are")));
        assert!(!is_match(&contains, &hit("K1", None, &[2], "unrelated")));

        let document = |item: &str| SearchHit {
            level: Level::Document,
            pages: Vec::new(),
            text: None,
            ..hit(item, None, &[], "")
        };
        assert!(is_match(&contains, &document("K1")), "a document hit matches on the item alone");
        assert!(!is_match(&contains, &document("K2")));
        assert!(!is_match(&by_attachment, &document("K9")), "the attachment's parent is unknown");
        let resolved = Query {
            parent_item: Some("K9".into()),
            ..by_attachment.clone()
        };
        assert!(is_match(&resolved, &document("K9")), "the attachment's parent item");
        assert!(!is_match(&resolved, &document("K1")));
    }

    #[test]
    fn an_element_hit_matches_on_its_page_and_the_text_of_its_chunk_or_description() {
        use crate::semantic::mineru::references::RefKind;
        use crate::semantic::search::HitElement;
        let equation = |chunk_text: Option<&str>, description: Option<&str>| SearchHit {
            level: Level::Equation,
            text: chunk_text.map(str::to_owned),
            element: Some(HitElement {
                kind: RefKind::Equation,
                label: Some("3".into()),
                content: "L = \\sum_i e_i^2".into(),
                description: description.map(str::to_owned),
                page: 2,
                chunk_ordinal: 4,
            }),
            ..hit("K1", Some("A1"), &[2], "")
        };
        let contains =
            query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\ncontains = \"squared error\"\n");
        assert!(is_match(&contains, &equation(Some("The squared error is"), None)), "the holding chunk's text");
        assert!(is_match(&contains, &equation(None, Some("The squared error of the fit."))), "its description");
        assert!(!is_match(&contains, &equation(None, None)), "the LaTeX alone lacks the words");
        let latex = query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\ncontains = \"e_i^2\"\n");
        assert!(is_match(&latex, &equation(None, None)), "its content");
        let elsewhere = query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [3]\n");
        assert!(!is_match(&elsewhere, &equation(Some("The squared error is"), None)), "its page decides");
    }

    #[test]
    fn rank_is_the_first_matching_position() {
        let q = query("[[query]]\ntext = \"q\"\nitem_key = \"K1\"\npages = [2]\n");
        let hits = [
            hit("K2", None, &[2], ""),
            hit("K1", None, &[9], ""),
            hit("K1", None, &[2], ""),
            hit("K1", None, &[2], ""),
        ];
        assert_eq!(first_rank(&q, &hits), Some(3));
        assert_eq!(first_rank(&q, &hits[..2]), None);
        assert_eq!(first_rank(&q, &[]), None);
    }

    fn result(index: usize, kind: Option<&str>, rank: Option<usize>) -> QueryResult {
        QueryResult {
            index,
            text: format!("query {index}"),
            kind: kind.map(str::to_owned),
            answer: true,
            hits: 20,
            rank,
            latency_ms: index as f64 * 10.0,
        }
    }

    /// A query that returned `hits` hits, none of them matching.
    fn returned(index: usize, answer: bool, hits: usize) -> QueryResult {
        QueryResult {
            answer,
            hits,
            ..result(index, None, None)
        }
    }

    #[test]
    fn unanswerable_queries_name_no_item_and_match_nothing() {
        let queries = parse_queries(
            "[[query]]\ntext = \"a\"\nitem_key = \"K1\"\npages = [3]\n\
             [[query]]\ntext = \"b\"\nanswer = false\nkind = \"off-topic\"\n",
        )
        .expect("valid");
        assert!(queries[0].answerable);
        assert!(!queries[1].answerable);
        assert_eq!(queries[1].kind.as_deref(), Some("off-topic"));
        assert!(!is_match(&queries[1], &hit("K1", None, &[3], "x")));
        for toml in [
            "[[query]]\ntext = \"b\"\nanswer = false\nitem_key = \"K1\"\n",
            "[[query]]\ntext = \"b\"\nanswer = false\npages = [1]\n",
        ] {
            let error = parse_queries(toml).expect_err(toml).to_string();
            assert!(error.contains("query 1: `answer = false`"), "{error}");
        }
    }

    #[test]
    fn metrics_cover_answerable_queries_and_count_empty_results() {
        // A thresholded profile: one of 40 answerable queries and two of three unanswerable ones
        // return nothing.
        let mut results: Vec<QueryResult> = (1..=39).map(|index| result(index, Some("concept"), Some(1))).collect();
        results.push(returned(40, true, 0));
        results.extend([returned(41, false, 0), returned(42, false, 0), returned(43, false, 4)]);
        let report = summarize(results, "dense", 20);
        assert_eq!(
            report.empty,
            Empty {
                answerable: 40,
                answerable_empty: 1,
                unanswerable: 3,
                abstained: 2,
            }
        );
        assert_eq!(report.recall.at_1, 39.0 / 40.0, "the empty answerable query is a miss");
        assert!((report.mrr - 39.0 / 40.0).abs() < 1e-12, "{}", report.mrr);
        assert!((report.ndcg_at_10 - 39.0 / 40.0).abs() < 1e-12, "{}", report.ndcg_at_10);
        assert_eq!(report.by_kind["concept"].queries, 39);

        let table = table(std::slice::from_ref(&report), &PriceBook::default());
        assert!(table.contains(" 40                   empty  query 40"), "{table}");
        assert!(table.contains(" 43                       -  [no answer] query 43"), "{table}");
        assert!(table.contains("queries=43 limit=20 unanswerable=3"), "{table}");
        let row = |cells: &[&str]| table.lines().any(|line| line.split_whitespace().eq(cells.iter().copied()));
        assert!(row(&["empty", "answerable", "1/40"]), "{table}");
        assert!(row(&["abstained", "2/3"]), "{table}");
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(
            json["empty"],
            serde_json::json!({"answerable": 40, "answerable_empty": 1, "unanswerable": 3, "abstained": 2})
        );
        assert_eq!(
            (json["queries"][40]["answer"].as_bool(), json["queries"][40]["hits"].as_u64()),
            (Some(false), Some(0))
        );
        assert!(json["queries"][0].get("answer").is_none(), "answerable is the default");
    }

    #[test]
    fn metrics_count_misses_and_group_by_kind() {
        let report = summarize(
            vec![
                result(1, Some("notation"), Some(1)),
                result(2, Some("notation"), Some(12)),
                result(3, Some("concept"), Some(5)),
                result(4, None, None),
            ],
            "dense",
            20,
        );
        assert_eq!(
            report.recall,
            Recall {
                at_1: 0.25,
                at_5: 0.5,
                at_10: 0.5,
                at_20: 0.75
            }
        );
        let expected_mrr = (1.0 + 1.0 / 12.0 + 0.2) / 4.0;
        assert!((report.mrr - expected_mrr).abs() < 1e-12, "{}", report.mrr);
        // Ranks 1 and 5 count within the top 10; 12 and the miss add nothing.
        let expected_ndcg = (1.0 + 1.0 / 6f64.log2()) / 4.0;
        assert!((report.ndcg_at_10 - expected_ndcg).abs() < 1e-12, "{}", report.ndcg_at_10);
        assert_eq!(report.latency.mean_ms, 25.0);
        assert_eq!(report.latency.p95_ms, 40.0);
        assert_eq!(
            report.by_kind,
            BTreeMap::from([
                (
                    "concept".to_owned(),
                    KindRecall {
                        queries: 1,
                        recall_at_10: 1.0
                    }
                ),
                (
                    "notation".to_owned(),
                    KindRecall {
                        queries: 2,
                        recall_at_10: 0.5
                    }
                ),
            ]),
            "queries without a kind are not grouped"
        );
    }

    #[test]
    fn all_misses_score_zero() {
        let report = summarize(vec![result(1, None, None)], "dense", 20);
        assert_eq!((report.recall.at_20, report.mrr), (0.0, 0.0));
        assert!(report.mrr.is_sign_positive() && report.ndcg_at_10.is_sign_positive(), "no -0.0 in reports");
        assert!(report.by_kind.is_empty());
    }

    #[test]
    fn reports_render_side_by_side_and_as_json() {
        let dense = summarize(vec![result(1, Some("notation"), Some(2)), result(2, None, None)], "dense", 20);
        let mut hybrid = summarize(vec![result(1, Some("notation"), Some(1)), result(2, None, Some(7))], "hybrid", 20);
        let key = |kind: Kind, endpoint: &str| crate::semantic::usage::Key {
            profile: Some("hybrid".into()),
            kind,
            endpoint: endpoint.into(),
            model: "m".into(),
            ..Default::default()
        };
        let tokens = crate::semantic::usage::Reported {
            input_tokens: Some(14),
            ..Default::default()
        };
        for _ in 0..2 {
            hybrid
                .spent
                .record(key(Kind::Embedding, "qwen3"), &crate::semantic::usage::Tally::of(Kind::Embedding, &tokens));
            hybrid.spent.record(key(Kind::Rerank, "bge"), &crate::semantic::usage::Tally::of(Kind::Rerank, &tokens));
        }
        let prices = PriceBook::default();
        let table = table(&[dense.clone(), hybrid], &prices);
        assert!(table.contains("  #  kind             dense    hybrid  query"), "{table}");
        assert!(table.contains("  1  notation             2         1  query 1"), "{table}");
        assert!(table.contains("  2                       -         7  query 2"), "{table}");
        assert!(table.contains("queries=2 limit=20"), "{table}");
        assert!(table.contains("\nmetric                      dense    hybrid\n"), "{table}");
        assert!(table.contains("\nrecall@10                   0.500     1.000\n"), "{table}");
        assert!(table.contains("\nmrr                         0.250     0.571\n"), "{table}");
        assert!(table.contains("\nrecall@10 notation (1)      1.000     1.000\n"), "{table}");
        assert!(table.contains("\nrequests                        0         4\n"), "{table}");
        assert!(table.contains("\nquery tokens                    0        28\n"), "{table}");
        assert!(table.contains("\nrerank searches                 0         2\n"), "{table}");
        assert!(table.contains("\ncost                           $0   unknown\n"), "{table}");
        let json = serde_json::to_value(&dense).expect("json");
        assert_eq!(json["profile"], "dense");
        assert_eq!(json["recall"]["@10"], 0.5);
        assert!(json["ndcg@10"].as_f64().is_some_and(|value| value > 0.3));
        assert_eq!(json["latency"]["mean_ms"], 15.0);
        assert_eq!(json["queries"][0]["rank"], 2);
        assert!(json["queries"][1]["rank"].is_null());
        assert_eq!(json["by_kind"]["notation"]["recall@10"], 1.0);
    }
}
