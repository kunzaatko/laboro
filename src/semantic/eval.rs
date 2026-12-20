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

use crate::semantic::mineru::references::RefKind;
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
    // The first relevant passage, written inline.
    #[serde(default)]
    item_key: Option<String>,
    #[serde(default)]
    attachment_key: Option<String>,
    #[serde(default)]
    pages: Vec<u64>,
    #[serde(default)]
    contains: Option<String>,
    #[serde(default)]
    grade: Option<u8>,
    /// Further relevant passages, `[[query.relevant]]`.
    #[serde(default)]
    relevant: Vec<RawPassage>,
    #[serde(default)]
    kind: Option<String>,
    /// `false`: the library holds no answer, and the query names no relevant item.
    #[serde(default = "answerable")]
    answer: bool,
    /// The element the answer shows, such as `equation 3`.
    #[serde(default)]
    element: Option<String>,
    #[serde(default)]
    split: Split,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPassage {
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
    grade: Option<u8>,
}

impl RawPassage {
    fn is_empty(&self) -> bool {
        self.item_key.is_none()
            && self.attachment_key.is_none()
            && self.pages.is_empty()
            && self.contains.is_none()
            && self.grade.is_none()
    }
}

const fn answerable() -> bool {
    true
}

/// Which part of the query file a query belongs to: tune on `dev`, confirm on `test`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Split {
    #[default]
    Dev,
    Test,
}

/// The queries `index eval --split` runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Splits {
    #[default]
    Dev,
    Test,
    All,
}

impl Splits {
    /// The queries of these splits, in file order; an error when none is left.
    pub(crate) fn select(self, queries: Vec<Query>) -> Result<Vec<Query>, EvalError> {
        let selected: Vec<Query> = queries
            .into_iter()
            .filter(|query| match self {
                Self::Dev => query.split == Split::Dev,
                Self::Test => query.split == Split::Test,
                Self::All => true,
            })
            .collect();
        if selected.is_empty() {
            return Err(EvalError::Invalid(format!("no query is in split {self:?}").to_lowercase()));
        }
        Ok(selected)
    }
}

/// The grade of a passage that names none.
const DEFAULT_GRADE: u8 = 1;
/// The highest grade a passage may have.
const MAX_GRADE: u8 = 3;

/// A passage that answers a query: where it is, and how well it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Passage {
    pub(crate) item_key: Option<String>,
    pub(crate) attachment_key: Option<String>,
    /// The parent item of `attachment_key`, looked up in the index before the queries run, so
    /// that document hits can match a query that names only an attachment.
    pub(crate) parent_item: Option<String>,
    pub(crate) pages: Vec<u64>,
    /// Whitespace-normalised and lowercased.
    pub(crate) contains: Option<String>,
    /// 1 (relevant) to 3 (the best answer).
    pub(crate) grade: u8,
}

/// The element a query's answer shows: `equation 3` is an equation labelled `3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ElementRef {
    pub(crate) kind: RefKind,
    pub(crate) label: String,
}

impl ElementRef {
    fn parse(text: &str) -> Option<Self> {
        let (kind, label) = text.trim().split_once(char::is_whitespace)?;
        let kind = match kind.to_lowercase().as_str() {
            "equation" => RefKind::Equation,
            "figure" => RefKind::Figure,
            "table" => RefKind::Table,
            _ => return None,
        };
        let label = label.trim().trim_start_matches('(').trim_end_matches(')').trim();
        (!label.is_empty()).then(|| Self {
            kind,
            label: label.to_owned(),
        })
    }
}

/// One validated query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Query {
    /// 1-based position in the file.
    pub(crate) index: usize,
    pub(crate) text: String,
    /// The passages that answer it; empty for an unanswerable query.
    pub(crate) relevant: Vec<Passage>,
    pub(crate) kind: Option<String>,
    /// Whether the library holds an answer; an unanswerable query is right to return nothing.
    pub(crate) answerable: bool,
    pub(crate) element: Option<ElementRef>,
    pub(crate) split: Split,
}

/// Lowercases and collapses whitespace, for the `contains` comparison.
fn normalise(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Validates one relevant passage; `Err` holds the message without the query position.
fn passage(raw: RawPassage) -> Result<Passage, String> {
    let non_empty = |value: Option<String>| value.filter(|text| !text.trim().is_empty());
    let (item_key, attachment_key) = (non_empty(raw.item_key), non_empty(raw.attachment_key));
    if item_key.is_none() && attachment_key.is_none() {
        return Err("needs `item_key` or `attachment_key`".into());
    }
    if raw.pages.is_empty() || raw.pages.contains(&0) {
        return Err("`pages` must list 1-based page numbers".into());
    }
    let grade = raw.grade.unwrap_or(DEFAULT_GRADE);
    if !(1..=MAX_GRADE).contains(&grade) {
        return Err(format!("`grade` must be 1 to {MAX_GRADE}"));
    }
    Ok(Passage {
        item_key,
        attachment_key,
        parent_item: None,
        pages: raw.pages,
        contains: non_empty(raw.contains).map(|text| normalise(&text)),
        grade,
    })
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
        .map(|(position, mut raw)| {
            let invalid = |message: &str| EvalError::Invalid(format!("query {}: {message}", position + 1));
            let inline = RawPassage {
                item_key: raw.item_key.take(),
                attachment_key: raw.attachment_key.take(),
                pages: std::mem::take(&mut raw.pages),
                contains: raw.contains.take(),
                grade: raw.grade.take(),
            };
            let kind = raw.kind.filter(|text| !text.trim().is_empty());
            if raw.text.trim().is_empty() {
                return Err(invalid("`text` must not be empty"));
            }
            let element = match raw.element.filter(|text| !text.trim().is_empty()) {
                Some(text) => Some(ElementRef::parse(&text).ok_or_else(|| {
                    invalid("`element` must be `equation`, `figure` or `table` and a label, such as \"equation 3\"")
                })?),
                None => None,
            };
            if !raw.answer {
                if !inline.is_empty() || !raw.relevant.is_empty() || element.is_some() {
                    return Err(invalid(
                        "`answer = false` names no relevant passage: drop `item_key`, `attachment_key`, `pages`, \
                         `contains`, `grade`, `relevant` and `element`",
                    ));
                }
                return Ok(Query {
                    index: position + 1,
                    text: raw.text,
                    relevant: Vec::new(),
                    kind,
                    answerable: false,
                    element: None,
                    split: raw.split,
                });
            }
            let inline = (!inline.is_empty() || raw.relevant.is_empty()).then_some(inline);
            let mut relevant = Vec::with_capacity(raw.relevant.len() + 1);
            if let Some(raw) = inline {
                relevant.push(passage(raw).map_err(|message| invalid(&message))?);
            }
            for (number, raw) in raw.relevant.into_iter().enumerate() {
                let passage =
                    passage(raw).map_err(|message| invalid(&format!("relevant {}: {message}", number + 1)))?;
                relevant.push(passage);
            }
            Ok(Query {
                index: position + 1,
                text: raw.text,
                relevant,
                kind,
                answerable: true,
                element,
                split: raw.split,
            })
        })
        .collect()
}

/// Whether `hit` is in `passage`. A chunk or element hit needs the passage's item or attachment
/// (every key it names), a page in `pages`, and `contains` in its text when given: a chunk's
/// text, or for an element its content, its description and the text of the chunk holding it
/// (`text`, which [`run`] fills in from the index). A document hit needs the passage's item, or the
/// parent item of its attachment.
fn in_passage(passage: &Passage, hit: &SearchHit) -> bool {
    if hit.level == Level::Document {
        return passage.item_key.as_deref().or(passage.parent_item.as_deref()) == Some(hit.item_key.as_str());
    }
    let element = hit.element.iter().flat_map(|element| [Some(&element.content), element.description.as_ref()]);
    let mut texts = hit.text.iter().chain(element.flatten());
    passage.item_key.as_deref().is_none_or(|key| key == hit.item_key)
        && passage.attachment_key.as_deref().is_none_or(|key| hit.attachment_key.as_deref() == Some(key))
        && hit.pages.iter().any(|page| passage.pages.contains(page))
        && passage.contains.as_deref().is_none_or(|needle| texts.any(|text| normalise(text).contains(needle)))
}

/// Whether `hit` is a correct answer: it is in one of the query's relevant passages. Nothing is for
/// an unanswerable query.
pub(crate) fn is_match(query: &Query, hit: &SearchHit) -> bool {
    query.relevant.iter().any(|passage| in_passage(passage, hit))
}

/// The 1-based position of the first matching hit.
pub(crate) fn first_rank(query: &Query, hits: &[SearchHit]) -> Option<usize> {
    hits.iter().position(|hit| is_match(query, hit)).map(|position| position + 1)
}

/// The cutoff of nDCG and of the element share.
const TOP: usize = 10;

/// nDCG@10 with graded relevance: a hit gains the grade of the best relevant passage it is in that
/// no higher hit was credited for (each passage counts once), discounted by `log2(1 + rank)`, and
/// the sum is divided by that of the passages in grade order. 0 for an unanswerable query.
pub(crate) fn ndcg_at_10(query: &Query, hits: &[SearchHit]) -> f64 {
    let discount = |rank: usize| 1.0 / (rank as f64 + 1.0).log2();
    let mut credited = vec![false; query.relevant.len()];
    let mut gained = 0.0;
    for (position, hit) in hits.iter().take(TOP).enumerate() {
        let best = query
            .relevant
            .iter()
            .enumerate()
            .filter(|(at, passage)| !credited[*at] && in_passage(passage, hit))
            .max_by_key(|(_, passage)| passage.grade)
            .map(|(at, _)| at);
        if let Some(at) = best {
            credited[at] = true;
            gained += f64::from(query.relevant[at].grade) * discount(position + 1);
        }
    }
    let mut grades: Vec<u8> = query.relevant.iter().map(|passage| passage.grade).collect();
    grades.sort_unstable_by(|a, b| b.cmp(a));
    let ideal: f64 =
        grades.iter().take(TOP).enumerate().map(|(position, grade)| f64::from(*grade) * discount(position + 1)).sum();
    if ideal > 0.0 {
        gained / ideal
    } else {
        0.0
    }
}

/// Whether one of the first 10 hits is relevant and shows the query's element; `None` for a query
/// without `element`.
pub(crate) fn element_found(query: &Query, hits: &[SearchHit]) -> Option<bool> {
    let wanted = query.element.as_ref()?;
    Some(hits.iter().take(TOP).any(|hit| {
        is_match(query, hit)
            && hit.element.as_ref().is_some_and(|element| {
                element.kind == wanted.kind && element.label.as_deref() == Some(wanted.label.as_str())
            })
    }))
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
    /// Graded nDCG@10 of the hits.
    #[serde(rename = "ndcg@10")]
    pub(crate) ndcg_at_10: f64,
    /// Whether a relevant hit within the first 10 shows the query's `element`; absent without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) element: Option<bool>,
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

/// How often the first 10 hits showed the element a query names.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct ElementShare {
    /// Answerable queries with an `element`.
    pub(crate) queries: usize,
    /// The share of them with a relevant hit within the first 10 that shows the element.
    #[serde(rename = "found@10")]
    pub(crate) found_at_10: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Report {
    pub(crate) profile: String,
    pub(crate) limit: u64,
    /// Over answerable queries only, like MRR and nDCG.
    pub(crate) recall: Recall,
    /// From the first relevant hit.
    pub(crate) mrr: f64,
    /// The mean of the queries' graded nDCG@10.
    #[serde(rename = "ndcg@10")]
    pub(crate) ndcg_at_10: f64,
    /// Absent when no query names an element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) element: Option<ElementShare>,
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

/// Computes recall@1/5/10/20, MRR, nDCG@10, the element share and recall@10 per kind over the
/// answerable queries, the empty results and the latency. A query without a rank is a miss at every
/// cutoff and adds 0 to MRR.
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
    let ndcg_at_10 = all.iter().fold(0.0, |sum, result| sum + result.ndcg_at_10) / total;
    let elements: Vec<bool> = all.iter().filter_map(|result| result.element).collect();
    let element = (!elements.is_empty()).then(|| ElementShare {
        queries: elements.len(),
        found_at_10: fraction(elements.iter().filter(|found| **found).count(), elements.len()),
    });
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
        element,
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
    if let Some(share) = first.element {
        row(&format!("element@10 ({})", share.queries), &|report| {
            report.element.map_or_else(|| "-".to_owned(), |share| format!("{:.3}", share.found_at_10))
        });
    }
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
    let attachments: Vec<String> =
        queries.iter().flat_map(|query| &query.relevant).filter_map(|passage| passage.attachment_key.clone()).collect();
    let parents = searcher.attachment_parents(profiles, &attachments).await.map_err(EvalError::Parents)?;
    let mut queries = queries.to_vec();
    for passage in queries.iter_mut().flat_map(|query| &mut query.relevant) {
        passage.parent_item = passage.attachment_key.as_ref().and_then(|key| parents.get(key).cloned());
    }
    let mut reports = Vec::with_capacity(profiles.len());
    for (round, profile) in profiles.iter().enumerate() {
        let mut results = Vec::with_capacity(queries.len());
        let mut spent = Ledger::default();
        for (position, query) in queries.iter().enumerate() {
            let id = round * queries.len() + position;
            progress.started(id, &format!("{profile}: query {}: {}", query.index, safe_text(&query.text)));
            let started = Instant::now();
            let searched = searcher.search(&query.text, limit, &filters, Some(profile)).await.map_err(|source| {
                EvalError::Search {
                    index: query.index,
                    profile: profile.clone(),
                    source,
                }
            })?;
            let latency_ms = millis(started.elapsed());
            let mut hits = searched.hits;
            if hits.iter().any(|hit| hit.element.is_some()) {
                let chunks = searcher.element_chunks(profile, &hits).await.map_err(|source| EvalError::Search {
                    index: query.index,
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
                index: query.index,
                text: query.text.clone(),
                kind: query.kind.clone(),
                answer: query.answerable,
                hits: hits.len(),
                rank: first_rank(query, &hits),
                ndcg_at_10: ndcg_at_10(query, &hits),
                element: element_found(query, &hits),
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
        assert_eq!(queries[0].relevant[0].contains.as_deref(), Some("mean value"));
        assert_eq!(queries[0].kind.as_deref(), Some("notation"));
        assert_eq!(queries[1].relevant[0].attachment_key.as_deref(), Some("A1"));
        assert_eq!((queries[1].index, queries[1].relevant[0].grade, queries[1].split), (2, 1, Split::Dev));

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
            ("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\ngrade = 4\n", "query 1: `grade`"),
            (
                "[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\n[[query.relevant]]\nitem_key = \"K\"\n",
                "query 1: relevant 1: `pages`",
            ),
            ("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\nelement = \"lemma 2\"\n", "`element`"),
            ("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\nsplit = \"train\"\n", "unknown variant"),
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
        let mut resolved = by_attachment.clone();
        resolved.relevant[0].parent_item = Some("K9".into());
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
    fn several_graded_passages_score_graded_ndcg_and_the_first_relevant_rank() {
        let graded = query(
            "[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\ngrade = 3\n\
             [[query.relevant]]\nattachment_key = \"A1\"\npages = [5]\n\
             [[query.relevant]]\nitem_key = \"K2\"\npages = [1]\ngrade = 2\n",
        );
        assert_eq!(graded.relevant.iter().map(|passage| passage.grade).collect::<Vec<_>>(), [3, 1, 2]);
        let best = hit("K1", Some("A1"), &[2], "");
        let weak = hit("K1", Some("A1"), &[5], "");
        let other = hit("K2", Some("A2"), &[1], "");
        let miss = hit("K9", None, &[1], "");
        let discount = |rank: f64| 1.0 / (rank + 1.0).log2();
        let ideal = 3.0 + 2.0 * discount(2.0) + discount(3.0);

        assert_eq!(first_rank(&graded, &[miss.clone(), weak.clone(), best.clone()]), Some(2), "any relevant passage");
        assert!((ndcg_at_10(&graded, &[best.clone(), other.clone(), weak.clone()]) - 1.0).abs() < 1e-12);
        let swapped = ndcg_at_10(&graded, &[weak.clone(), other.clone(), best.clone()]);
        let expected = (1.0 + 2.0 * discount(2.0) + 3.0 * discount(3.0)) / ideal;
        assert!((swapped - expected).abs() < 1e-12, "{swapped} != {expected}");
        let repeated = ndcg_at_10(&graded, &[best.clone(), best.clone(), miss.clone()]);
        assert!((repeated - 3.0 / ideal).abs() < 1e-12, "a passage counts once: {repeated}");

        let mut eleventh = vec![miss.clone(); 10];
        eleventh.push(best);
        assert_eq!(ndcg_at_10(&graded, &eleventh), 0.0, "only the first 10 count");
        let single = query("[[query]]\ntext = \"q\"\nitem_key = \"K9\"\npages = [1]\n");
        let at_three = ndcg_at_10(&single, &[weak, other, miss]);
        assert!((at_three - discount(3.0)).abs() < 1e-12, "one passage: 1 / log2(1 + rank)");
    }

    #[test]
    fn the_element_share_counts_relevant_hits_that_show_the_element() {
        use crate::semantic::search::HitElement;
        let with_element = |label: &str, pages: &[u64]| SearchHit {
            element: Some(HitElement {
                kind: RefKind::Equation,
                label: Some(label.into()),
                content: "x".into(),
                description: None,
                page: 2,
                chunk_ordinal: 0,
            }),
            ..hit("K1", Some("A1"), pages, "")
        };
        let wanted =
            query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\nelement = \"Equation (3)\"\n");
        assert_eq!(
            wanted.element,
            Some(ElementRef {
                kind: RefKind::Equation,
                label: "3".into()
            })
        );
        assert_eq!(element_found(&wanted, &[with_element("3", &[2])]), Some(true));
        assert_eq!(element_found(&wanted, &[with_element("4", &[2])]), Some(false), "another equation");
        assert_eq!(element_found(&wanted, &[with_element("3", &[7])]), Some(false), "not a relevant hit");
        let plain = query("[[query]]\ntext = \"q\"\nattachment_key = \"A1\"\npages = [2]\n");
        assert_eq!(element_found(&plain, &[with_element("3", &[2])]), None);

        let mut found = result(1, None, Some(1));
        found.element = Some(true);
        let mut missed = result(2, None, Some(1));
        missed.element = Some(false);
        let report = summarize(vec![found, missed, result(3, None, Some(1))], "p", 20);
        assert_eq!(
            report.element,
            Some(ElementShare {
                queries: 2,
                found_at_10: 0.5
            })
        );
        let table = table(std::slice::from_ref(&report), &PriceBook::default());
        assert!(table.lines().any(|line| line.split_whitespace().eq(["element@10", "(2)", "0.500"])), "{table}");
        assert_eq!(summarize(vec![result(1, None, Some(1))], "p", 20).element, None);
    }

    #[test]
    fn splits_select_their_queries_in_file_order() {
        let queries = parse_queries(
            "[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\n\
             [[query]]\ntext = \"b\"\nitem_key = \"K\"\npages = [1]\nsplit = \"test\"\n\
             [[query]]\ntext = \"c\"\nanswer = false\nsplit = \"dev\"\n",
        )
        .expect("valid");
        let indexes = |splits: Splits| -> Vec<usize> {
            splits.select(queries.clone()).expect("some queries").iter().map(|query| query.index).collect()
        };
        assert_eq!(indexes(Splits::Dev), [1, 3]);
        assert_eq!(indexes(Splits::Test), [2], "the file position is kept");
        assert_eq!(indexes(Splits::All), [1, 2, 3]);
        let dev_only = parse_queries("[[query]]\ntext = \"a\"\nitem_key = \"K\"\npages = [1]\n").expect("valid");
        let error = Splits::Test.select(dev_only).expect_err("no test query").to_string();
        assert!(error.contains("no query is in split test"), "{error}");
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
            ndcg_at_10: rank.filter(|rank| *rank <= 10).map_or(0.0, |rank| 1.0 / (rank as f64 + 1.0).log2()),
            element: None,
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
            "[[query]]\ntext = \"b\"\nanswer = false\nelement = \"figure 2\"\n",
            "[[query]]\ntext = \"b\"\nanswer = false\n[[query.relevant]]\nitem_key = \"K1\"\npages = [1]\n",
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
