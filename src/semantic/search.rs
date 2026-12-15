//! Semantic search: filter mapping, hit mapping and the embed-then-query flow.
//!
//! Filters and hits are pure functions over Qdrant payload paths and JSON; only
//! [`Searcher::search`] performs I/O. Hits come from the point payload alone, so no
//! Zotero request is needed to cite them.

use qdrant_client::qdrant::{Condition, Filter, Range};
use serde::Serialize;
use serde_json::Value;

use crate::semantic::embedding::{EmbeddingClient, EmbeddingError};
use crate::semantic::mineru::references::Reference;
use crate::semantic::qdrant::{QdrantError, QdrantStore};
use crate::semantic::resource_uri;

pub(crate) const ITEM_KEY: &str = "zotero.parent_item.key";
pub(crate) const ITEM_TYPE: &str = "zotero.parent_item.itemType";
pub(crate) const TAGS: &str = "zotero.parent_item.tags";
pub(crate) const COLLECTIONS: &str = "zotero.parent_item.collections";
pub(crate) const CREATORS: &str = "zotero.parent_item.creators";
pub(crate) const YEAR: &str = "zotero.parent_item.year";
pub(crate) const BIBLIOGRAPHY: &str = "chunk.bibliography";

/// Curated search filters; every present filter must match (AND).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SemanticFilters {
    pub(crate) item_keys: Vec<String>,
    pub(crate) item_types: Vec<String>,
    /// Matches chunks of items carrying any of these tags.
    pub(crate) tags: Vec<String>,
    pub(crate) collection_key: Option<String>,
    /// Full-text match on the creators' display names.
    pub(crate) creator: Option<String>,
    pub(crate) year_from: Option<i64>,
    pub(crate) year_to: Option<i64>,
    /// Bibliography chunks (reference lists) are excluded unless this is set.
    pub(crate) include_bibliography: bool,
}

/// Maps the filters onto payload conditions ANDed together, plus `must_not bibliography == true`
/// unless bibliography chunks are included; `None` when nothing is constrained.
pub(crate) fn build_filter(filters: &SemanticFilters) -> Option<Filter> {
    let mut must = Vec::new();
    for (field, values) in [(ITEM_KEY, &filters.item_keys), (ITEM_TYPE, &filters.item_types), (TAGS, &filters.tags)] {
        if !values.is_empty() {
            must.push(Condition::matches(field, values.clone()));
        }
    }
    if let Some(key) = &filters.collection_key {
        must.push(Condition::matches(COLLECTIONS, key.clone()));
    }
    if let Some(creator) = &filters.creator {
        must.push(Condition::matches_text(CREATORS, creator.clone()));
    }
    if filters.year_from.is_some() || filters.year_to.is_some() {
        must.push(Condition::range(
            YEAR,
            Range {
                gte: filters.year_from.map(|year| year as f64),
                lte: filters.year_to.map(|year| year as f64),
                ..Default::default()
            },
        ));
    }
    let must_not = if filters.include_bibliography {
        Vec::new()
    } else {
        vec![Condition::matches(BIBLIOGRAPHY, true)]
    };
    (!must.is_empty() || !must_not.is_empty()).then(|| Filter {
        must,
        must_not,
        ..Default::default()
    })
}

/// One matching chunk with the facts needed to cite it.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub(crate) struct SearchHit {
    /// Cosine similarity of the chunk to the query; higher is closer.
    pub score: f32,
    /// Zotero key of the parent item; pass it to `zotero_get_items`.
    pub item_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Creator display names, `Last, First` or a single name.
    pub creators: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_type: Option<String>,
    /// Zotero key of the PDF attachment the chunk comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_key: Option<String>,
    /// Headings above the chunk, outermost first.
    pub heading_path: Vec<String>,
    /// PDF page numbers the chunk spans.
    pub pages: Vec<u64>,
    /// The chunk text.
    pub text: String,
    /// MCP resource URIs for the chunk's pages (Markdown text) and images; empty without an
    /// attachment key. Read them with `resources/read`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
    /// Equations, figures and tables the chunk refers to, resolved within the document: `kind`,
    /// `label`, `page` and `text` (the LaTeX or the caption). Omitted when the chunk has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
}

/// Builds a hit from a point's score and payload; `None` when the payload lacks an item key.
pub(crate) fn hit_from_payload(score: f32, payload: &Value) -> Option<SearchHit> {
    let text_at = |pointer: &str| payload.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
    let list_at = |pointer: &str| -> Vec<String> {
        payload
            .pointer(pointer)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    };
    let attachment_key = text_at("/zotero/attachment/key");
    let pages: Vec<u64> = payload
        .pointer("/chunk/pages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    let resources = attachment_key.as_deref().map_or_else(Vec::new, |attachment| {
        let page_uris = pages.iter().map(|page| resource_uri::page_uri(attachment, *page));
        let image_uris =
            list_at("/chunk/images").into_iter().filter_map(|image| resource_uri::image_uri(attachment, &image));
        page_uris.chain(image_uris).collect()
    });
    Some(SearchHit {
        score,
        item_key: text_at("/zotero/parent_item/key")?,
        title: text_at("/zotero/parent_item/title"),
        creators: list_at("/zotero/parent_item/creators"),
        year: payload.pointer("/zotero/parent_item/year").and_then(Value::as_u64).and_then(|year| year.try_into().ok()),
        item_type: text_at("/zotero/parent_item/itemType"),
        attachment_key,
        heading_path: list_at("/chunk/heading_path"),
        pages,
        text: text_at("/chunk/text").unwrap_or_default(),
        resources,
        references: payload
            .pointer("/chunk/references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|reference| serde_json::from_value(reference.clone()).ok())
            .collect(),
    })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SearchError {
    #[error(transparent)]
    Embedding(#[from] EmbeddingError),
    #[error(transparent)]
    Qdrant(#[from] QdrantError),
    #[error("collection {0:?} does not exist; run `zotero-mcp index sync --all` first")]
    CollectionMissing(String),
    #[error("the embedding endpoint returned no vector for the query")]
    NoVector,
}

/// Embeds a query and searches the collection's `dense` vector.
pub(crate) struct Searcher {
    embedder: EmbeddingClient,
    store: QdrantStore,
    query_prefix: String,
    collection: String,
}

impl Searcher {
    pub(crate) fn new(embedder: EmbeddingClient, store: QdrantStore, query_prefix: String, collection: String) -> Self {
        Self {
            embedder,
            store,
            query_prefix,
            collection,
        }
    }

    /// Hits ordered by score, at most `limit`.
    pub(crate) async fn search(
        &self,
        query: &str,
        limit: u64,
        filters: &SemanticFilters,
    ) -> Result<Vec<SearchHit>, SearchError> {
        if !self.store.collection_exists().await? {
            return Err(SearchError::CollectionMissing(self.collection.clone()));
        }
        let text = format!("{}{query}", self.query_prefix);
        let vector = self.embedder.embed(&[text]).await?.into_iter().next().ok_or(SearchError::NoVector)?;
        let points = self.store.search(vector, build_filter(filters), limit).await?;
        Ok(points.iter().filter_map(|(score, payload)| hit_from_payload(*score, payload)).collect())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn default_filter_only_excludes_bibliography_chunks() {
        let excluded = Filter {
            must_not: vec![Condition::matches("chunk.bibliography", true)],
            ..Default::default()
        };
        assert_eq!(build_filter(&SemanticFilters::default()), Some(excluded));
        let included = SemanticFilters {
            include_bibliography: true,
            ..Default::default()
        };
        assert_eq!(build_filter(&included), None);
    }

    fn without_bibliography(must: impl IntoIterator<Item = Condition>) -> Filter {
        Filter {
            must: must.into_iter().collect(),
            must_not: vec![Condition::matches("chunk.bibliography", true)],
            ..Default::default()
        }
    }

    #[test]
    fn every_filter_maps_to_its_payload_path_and_is_anded() {
        let filter = build_filter(&SemanticFilters {
            item_keys: vec!["ABCD2345".into()],
            item_types: vec!["journalArticle".into(), "book".into()],
            tags: vec!["ml".into()],
            collection_key: Some("COLL0001".into()),
            creator: Some("Lovelace".into()),
            year_from: Some(2020),
            year_to: Some(2024),
            include_bibliography: false,
        })
        .expect("filters are set");
        let expected = without_bibliography([
            Condition::matches("zotero.parent_item.key", vec!["ABCD2345".to_owned()]),
            Condition::matches("zotero.parent_item.itemType", vec!["journalArticle".to_owned(), "book".to_owned()]),
            Condition::matches("zotero.parent_item.tags", vec!["ml".to_owned()]),
            Condition::matches("zotero.parent_item.collections", "COLL0001".to_owned()),
            Condition::matches_text("zotero.parent_item.creators", "Lovelace"),
            Condition::range(
                "zotero.parent_item.year",
                Range {
                    gte: Some(2020.0),
                    lte: Some(2024.0),
                    ..Default::default()
                },
            ),
        ]);
        assert_eq!(filter, expected);
    }

    #[test]
    fn year_bounds_are_independent_and_empty_lists_are_ignored() {
        let only_from = build_filter(&SemanticFilters {
            year_from: Some(2020),
            tags: Vec::new(),
            ..Default::default()
        })
        .expect("year filter");
        assert_eq!(
            only_from,
            without_bibliography([Condition::range(
                "zotero.parent_item.year",
                Range {
                    gte: Some(2020.0),
                    ..Default::default()
                }
            )])
        );
        let only_to = build_filter(&SemanticFilters {
            year_to: Some(1999),
            ..Default::default()
        })
        .expect("year filter");
        assert_eq!(
            only_to,
            without_bibliography([Condition::range(
                "zotero.parent_item.year",
                Range {
                    lte: Some(1999.0),
                    ..Default::default()
                }
            )])
        );
    }

    #[test]
    fn hit_is_built_from_the_payload_alone() {
        let payload = json!({
            "zotero": {
                "parent_item": {"key": "ABCD2345", "title": "A Paper", "creators": ["Lovelace, Ada"],
                                "year": 2019, "itemType": "journalArticle"},
                "attachment": {"key": "ATTACH01"}
            },
            "chunk": {"text": "Body text.", "heading_path": ["2 Methods"], "pages": [3, 4],
                      "images": ["images/a.png", "data/odd.png"],
                      "references": [{"kind": "equation", "label": "3", "page": 2, "text": "x = y"},
                                     {"kind": "unknown", "label": "9", "page": 1, "text": "skipped"}]},
            "index": {"fingerprint": "x"}
        });
        let hit = hit_from_payload(0.75, &payload).expect("hit");
        assert_eq!(
            serde_json::to_value(&hit).expect("serializes"),
            json!({
                "score": 0.75, "item_key": "ABCD2345", "title": "A Paper", "creators": ["Lovelace, Ada"],
                "year": 2019, "item_type": "journalArticle", "attachment_key": "ATTACH01",
                "heading_path": ["2 Methods"], "pages": [3, 4], "text": "Body text.",
                "resources": ["zotero://attachments/ATTACH01/pages/3", "zotero://attachments/ATTACH01/pages/4",
                              "zotero://attachments/ATTACH01/images/a.png"],
                "references": [{"kind": "equation", "label": "3", "page": 2, "text": "x = y"}]
            })
        );
        let sparse = hit_from_payload(0.5, &json!({"zotero": {"parent_item": {"key": "K"}}})).expect("hit");
        assert_eq!((sparse.title, sparse.year, sparse.text.as_str()), (None, None, ""));
        assert!(sparse.resources.is_empty(), "no attachment key, no resource links");
        assert!(sparse.references.is_empty());
        assert!(hit_from_payload(0.5, &json!({"chunk": {"text": "orphan"}})).is_none());
    }
}
