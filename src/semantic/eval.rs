//! `index eval`: measures retrieval quality for a hand-written query file.
//!
//! Each query runs through [`Searcher::search`], the path `zotero_semantic_search` uses, with the
//! default filters (so bibliography chunks are excluded). Parsing, matching and the metrics are
//! pure functions; only [`run`] performs I/O. Nothing is written and no lock is taken.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::semantic::progress::{Progress, TargetWeight};
use crate::semantic::search::{SearchError, SearchHit, SearchMode, Searcher, SemanticFilters};
use crate::text::safe_text;

/// Hits retrieved per query unless `--limit` says otherwise.
pub(crate) const DEFAULT_LIMIT: u64 = 20;

/// Query text longer than this is shortened in the table.
const TABLE_TEXT_CHARS: usize = 60;

#[derive(Debug, thiserror::Error)]
pub(crate) enum EvalError {
    #[error("invalid query file: {0}")]
    Invalid(String),
    #[error("search failed for query {index}: {source}")]
    Search {
        index: usize,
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
}

/// One validated query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Query {
    pub(crate) text: String,
    pub(crate) item_key: Option<String>,
    pub(crate) attachment_key: Option<String>,
    pub(crate) pages: Vec<u64>,
    /// Whitespace-normalised and lowercased.
    pub(crate) contains: Option<String>,
    pub(crate) kind: Option<String>,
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
                pages: raw.pages,
                contains: non_empty(raw.contains).map(|text| normalise(&text)),
                kind: non_empty(raw.kind),
            })
        })
        .collect()
}

/// Whether `hit` is a correct answer: the expected item or attachment (every key the query
/// names), a page in `pages`, and `contains` in its text when given.
pub(crate) fn is_match(query: &Query, hit: &SearchHit) -> bool {
    query.item_key.as_deref().is_none_or(|key| key == hit.item_key)
        && query.attachment_key.as_deref().is_none_or(|key| hit.attachment_key.as_deref() == Some(key))
        && hit.pages.iter().any(|page| query.pages.contains(page))
        && query.contains.as_deref().is_none_or(|needle| normalise(&hit.text).contains(needle))
}

/// The 1-based position of the first matching hit.
pub(crate) fn first_rank(query: &Query, hits: &[SearchHit]) -> Option<usize> {
    hits.iter().position(|hit| is_match(query, hit)).map(|position| position + 1)
}

/// The outcome of one query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct QueryResult {
    /// 1-based position in the file.
    pub(crate) index: usize,
    pub(crate) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<String>,
    /// Rank of the first matching hit; absent when nothing within the limit matched.
    pub(crate) rank: Option<usize>,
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Report {
    pub(crate) mode: SearchMode,
    pub(crate) limit: u64,
    pub(crate) recall: Recall,
    pub(crate) mrr: f64,
    /// Only queries with a `kind` are listed.
    pub(crate) by_kind: BTreeMap<String, KindRecall>,
    pub(crate) queries: Vec<QueryResult>,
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

/// Computes recall@1/5/10/20, MRR and recall@10 per kind. A query without a rank is a miss at every
/// cutoff and adds 0 to MRR.
pub(crate) fn summarize(queries: Vec<QueryResult>, mode: SearchMode, limit: u64) -> Report {
    let all: Vec<&QueryResult> = queries.iter().collect();
    let mrr = all.iter().filter_map(|result| result.rank).map(|rank| 1.0 / rank as f64).sum::<f64>()
        / all.len().max(1) as f64;
    let mut grouped: BTreeMap<&str, Vec<&QueryResult>> = BTreeMap::new();
    for result in &queries {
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
        mode,
        limit,
        recall: Recall {
            at_1: found_within(&all, 1),
            at_5: found_within(&all, 5),
            at_10: found_within(&all, 10),
            at_20: found_within(&all, 20),
        },
        mrr,
        by_kind,
        queries,
    }
}

impl Report {
    /// A human-readable table: one row per query, then the metrics.
    pub(crate) fn table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{:>3}  {:>4}  {:<12}  query", "#", "rank", "kind");
        for result in &self.queries {
            let rank = result.rank.map_or_else(|| "-".to_owned(), |rank| rank.to_string());
            let mut text: String = safe_text(&result.text).chars().take(TABLE_TEXT_CHARS).collect();
            if result.text.chars().count() > TABLE_TEXT_CHARS {
                text.push_str("...");
            }
            let _ = writeln!(
                out,
                "{:>3}  {:>4}  {:<12}  {text}",
                result.index,
                rank,
                safe_text(result.kind.as_deref().unwrap_or("")),
            );
        }
        let _ = writeln!(out, "\nmode={} queries={} limit={}", self.mode, self.queries.len(), self.limit);
        let _ = writeln!(
            out,
            "recall@1={:.3} recall@5={:.3} recall@10={:.3} recall@20={:.3} mrr={:.3}",
            self.recall.at_1, self.recall.at_5, self.recall.at_10, self.recall.at_20, self.mrr
        );
        if !self.by_kind.is_empty() {
            let _ = writeln!(out, "\nrecall@10 by kind:");
            for (kind, stats) in &self.by_kind {
                let _ =
                    writeln!(out, "  {:<12} {:.3} ({} queries)", safe_text(kind), stats.recall_at_10, stats.queries);
            }
        }
        out
    }
}

/// Runs every query through the search with the default filters and summarizes the ranks. `mode`
/// overrides `[search].mode`; the report names the mode that ran. Each query is one `progress` target.
pub(crate) async fn run(
    searcher: &Searcher,
    queries: &[Query],
    limit: u64,
    mode: Option<SearchMode>,
    progress: &dyn Progress,
) -> Result<Report, EvalError> {
    let filters = SemanticFilters::default();
    let mode = searcher.effective_mode(mode);
    let mut results = Vec::with_capacity(queries.len());
    let weights: Vec<TargetWeight> = (0..queries.len())
        .map(|id| TargetWeight {
            id,
            pages: 1,
            estimated: false,
            extract: false,
            write: false,
        })
        .collect();
    progress.planned(&weights);
    for (position, query) in queries.iter().enumerate() {
        progress.started(position, &format!("query {}: {}", position + 1, safe_text(&query.text)));
        let hits =
            searcher.search(&query.text, limit, &filters, Some(mode)).await.map_err(|source| EvalError::Search {
                index: position + 1,
                source,
            })?;
        results.push(QueryResult {
            index: position + 1,
            text: query.text.clone(),
            kind: query.kind.clone(),
            rank: first_rank(query, &hits),
        });
        progress.finished(position, None);
    }
    Ok(summarize(results, mode, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(item: &str, attachment: Option<&str>, pages: &[u64], text: &str) -> SearchHit {
        SearchHit {
            links: None,
            score: 0.5,
            item_key: item.to_owned(),
            title: None,
            creators: Vec::new(),
            year: None,
            item_type: None,
            attachment_key: attachment.map(str::to_owned),
            heading_path: Vec::new(),
            pages: pages.to_vec(),
            text: text.to_owned(),
            resources: Vec::new(),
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
            rank,
        }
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
            SearchMode::Dense,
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
        let report = summarize(vec![result(1, None, None)], SearchMode::Dense, 20);
        assert_eq!((report.recall.at_20, report.mrr), (0.0, 0.0));
        assert!(report.by_kind.is_empty());
    }

    #[test]
    fn report_renders_as_table_and_json() {
        let report =
            summarize(vec![result(1, Some("notation"), Some(2)), result(2, None, None)], SearchMode::Keyword, 20);
        let table = report.table();
        assert!(table.contains("  1     2  notation      query 1"), "{table}");
        assert!(table.contains("  2     -                query 2"), "{table}");
        assert!(table.contains("mode=keyword queries=2 limit=20"), "{table}");
        assert!(table.contains("recall@1=0.000 recall@5=0.500 recall@10=0.500 recall@20=0.500 mrr=0.250"), "{table}");
        assert!(table.contains("notation     1.000 (1 queries)"), "{table}");
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["mode"], "keyword");
        assert_eq!(json["recall"]["@10"], 0.5);
        assert_eq!(json["queries"][0]["rank"], 2);
        assert!(json["queries"][1]["rank"].is_null());
        assert_eq!(json["by_kind"]["notation"]["recall@10"], 1.0);
    }
}
