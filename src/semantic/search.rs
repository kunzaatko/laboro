//! Semantic search: retrieval profiles compiled to Qdrant queries, filter mapping and hit mapping.
//!
//! [`compile`], [`build_filter`] and [`hit_from_payload`] are pure functions over Qdrant payload
//! paths and JSON; only [`Searcher::search`] performs I/O (query embeddings, the documents stage,
//! the main query and the rerank). Hits come from the point payload alone, so no Zotero request
//! is needed to cite them. A search returns what its model requests spent, by profile and
//! endpoint, for the caller to report and log.

use std::collections::BTreeMap;

use futures::future::try_join_all;
use qdrant_client::qdrant::{Condition, Filter};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::semantic::embedding::{EmbeddingClient, EmbeddingError};
use crate::semantic::filter::{self, CheckedFilter, Levels};
use crate::semantic::mineru::references::{RefKind, Reference};
use crate::semantic::profiles::{Level, Profiles, RerankStage, RerankText, RetrievalProfile, VectorKind};
use crate::semantic::qdrant::{Branch, PointQuery, QdrantError, QdrantStore, VectorValue, level_condition};
use crate::semantic::rerank::{RerankClient, RerankError};
use crate::semantic::resource_uri;
use crate::semantic::usage::{Key, Kind, Ledger, Tally};

pub(crate) const ITEM_KEY: &str = crate::semantic::qdrant::ITEM_KEY;
pub(crate) const BIBLIOGRAPHY: &str = "chunk.bibliography";
const COLLECTIONS: &str = "zotero.parent_item.collections";

/// The most points of one chunk a grouped search keeps: the chunk and the elements that matched.
pub(crate) const GROUP_SIZE: u64 = 3;
/// Where a grouped search puts the element roots of a chunk's group into its payload, for
/// [`hit_from_payload`].
const MATCHED: &str = "matched";
/// The most values a facet lists.
pub(crate) const FACET_LIMIT: u64 = 1000;

/// What restricts a search: the caller's checked filter, the bibliography exclusion and the
/// server's collection scope.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SemanticFilters {
    /// The caller's filter, validated against the filter-field table.
    pub(crate) filter: Option<CheckedFilter>,
    /// Bibliography chunks (reference lists) are excluded unless this is set.
    pub(crate) include_bibliography: bool,
    /// Only points whose parent item is in one of these collections (`laboro mcp --scope`).
    pub(crate) collections: Option<Vec<String>>,
}

/// The condition a collection scope adds: the parent item is in one of `collections`.
pub(crate) fn scope_condition(collections: &[String]) -> Condition {
    Condition::matches(COLLECTIONS, collections.to_vec())
}

/// The caller's filter and the collection scope as `must` conditions, plus `must_not bibliography
/// == true` unless bibliography chunks are included; `None` when nothing is constrained.
pub(crate) fn build_filter(filters: &SemanticFilters) -> Option<Filter> {
    let must: Vec<Condition> = filters
        .filter
        .as_ref()
        .map(CheckedFilter::filter)
        .filter(|filter| **filter != Filter::default())
        .map(|filter| Condition::from(filter.clone()))
        .into_iter()
        .chain(filters.collections.as_deref().map(scope_condition))
        .collect();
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

/// One matching point with the facts needed to cite it: a chunk (a passage of a PDF, with the
/// equations, figures and tables of it that matched) or a document (an item's metadata).
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub(crate) struct SearchHit {
    /// Relevance to the query; higher is better. It is the score of the profile's last stage:
    /// cosine similarity (one dense prefetch), BM25 score (one keyword prefetch), fused score
    /// (several prefetches; for a chunk with matched elements, its best point's) or the reranker's
    /// score. Scores compare only within one response.
    pub score: f32,
    /// `chunk` (a passage, with pages and text) or `document` (an item, with its abstract).
    pub level: Level,
    /// Zotero key of the parent item: its metadata is under this key in `items`.
    pub item_key: String,
    /// The item's metadata, given once per response in `items` (see [`HitItem`]).
    #[serde(skip)]
    pub title: Option<String>,
    #[serde(skip)]
    pub creators: Vec<String>,
    #[serde(skip)]
    pub year: Option<u32>,
    #[serde(skip)]
    pub item_type: Option<String>,
    #[serde(skip)]
    pub doi: Option<String>,
    #[serde(skip)]
    pub citation_key: Option<String>,
    /// Document hits: the item's abstract, when it has one.
    #[serde(rename = "abstract", skip_serializing_if = "Option::is_none")]
    pub abstract_note: Option<String>,
    /// Chunk hits: the Zotero key of the PDF attachment the chunk comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_key: Option<String>,
    /// Chunk hits: headings above the chunk, outermost first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub heading_path: Vec<String>,
    /// Chunk hits: PDF page numbers the chunk spans.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<u64>,
    /// Chunk hits: the chunk text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Chunk hits of a profile that searches equations, figures or tables: those of the chunk that
    /// matched the query, best first; they are why the chunk was returned.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub matched: Vec<MatchedElement>,
    /// `laboro://` URIs of the hit's images and pages (pages only with `detail: full` over MCP);
    /// read them with `zotero_read_document` (`uri`) or `resources/read`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<String>,
    /// Chunk hits over MCP: `laboro://attachments/{key}/sections/{position}`, the section that holds
    /// the chunk, when its extraction is cached. Read it for the surrounding text; the outline
    /// (`.../sections`) lists every section with its size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Document hits over MCP: the item's PDF attachments with their outline URIs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<HitAttachment>,
    /// Chunk hits: the attachment's Zotero `md5`, which locates its cached extraction.
    #[serde(skip)]
    pub(crate) attachment_md5: Option<String>,
    /// Equations, figures and tables the chunk refers to, resolved within the document: `kind`,
    /// `label`, `page` and `text` (the LaTeX or the caption). Omitted when the chunk has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    /// Zotero desktop links: open them in Zotero to show the item or a page to the user; cite a
    /// passage with its page link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<HitLinks>,
}

/// The metadata of a hit's item, given once per response.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub(crate) struct HitItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Creator display names, `Last, First` or a single name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub creators: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_type: Option<String>,
    #[serde(rename = "DOI", skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citation_key: Option<String>,
}

/// The items of `hits` by item key, each once.
pub(crate) fn hit_items(hits: &[SearchHit]) -> BTreeMap<String, HitItem> {
    hits.iter()
        .map(|hit| {
            let item = HitItem {
                title: hit.title.clone(),
                creators: hit.creators.clone(),
                year: hit.year,
                item_type: hit.item_type.clone(),
                doi: hit.doi.clone(),
                citation_key: hit.citation_key.clone(),
            };
            (hit.item_key.clone(), item)
        })
        .collect()
}

/// An equation run, figure or table of a chunk hit that matched the query.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub(crate) struct MatchedElement {
    /// `equation`, `figure` or `table`.
    pub kind: RefKind,
    /// The equation tags of the run, or the figure or table number, as `references` give them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The equations' LaTeX (one per line), the figure's caption, or the table's caption and rows.
    pub content: String,
    /// LLM-written description, when the index was enriched with element descriptions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 1-based PDF page.
    pub page: u32,
    /// Figures and tables: `laboro://attachments/{key}/images/...`, the element's own image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// The `element` payload root, as far as a matched element shows it.
#[derive(Deserialize)]
struct ElementRoot {
    kind: RefKind,
    #[serde(default)]
    labels: Vec<String>,
    content: String,
    #[serde(default)]
    description: Option<String>,
    page: u32,
    #[serde(default)]
    image: Option<String>,
}

impl MatchedElement {
    /// The element of an `element` payload root of attachment `attachment`.
    fn from_root(root: &Value, attachment: Option<&str>) -> Option<Self> {
        let root: ElementRoot = serde_json::from_value(root.clone()).ok()?;
        Some(Self {
            kind: root.kind,
            labels: root.labels,
            content: root.content,
            description: root.description.filter(|text| !text.trim().is_empty()),
            page: root.page,
            image: attachment.zip(root.image).and_then(|(key, image)| resource_uri::image_uri(key, &image)),
        })
    }
}

/// A PDF attachment of a document hit.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub(crate) struct HitAttachment {
    /// The attachment key; read it with `zotero_read_document`.
    pub key: String,
    /// `laboro://attachments/{key}/sections`, when its extraction is cached: the outline with
    /// section sizes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
}

/// The `links` payload root of a hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct HitLinks {
    /// `zotero://select/...`: selects the parent item in the library.
    pub item: String,
    /// Chunk hits: `zotero://open-pdf/...`, opens the PDF.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf: Option<String>,
    /// Chunk hits: `zotero://open-pdf/...?page=N` for each entry of `pages`, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
}

/// Builds a hit from a chunk or document point's score and payload, with the elements a grouped
/// search put under `matched`; `None` when the payload lacks an item key or is an element's.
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
    let level = payload
        .pointer("/index/level")
        .and_then(|level| serde_json::from_value(level.clone()).ok())
        .unwrap_or(Level::Chunk);
    if level.is_element() {
        return None;
    }
    let attachment_key = text_at("/zotero/attachment/key");
    let pages: Vec<u64> = crate::semantic::index::point_pages(payload).into_iter().map(u64::from).collect();
    let resources = attachment_key.as_deref().map_or_else(Vec::new, |attachment| {
        let page_uris = pages.iter().map(|page| resource_uri::page_uri(attachment, *page));
        let images = list_at("/chunk/images");
        let image_uris = images.into_iter().filter_map(|image| resource_uri::image_uri(attachment, &image));
        page_uris.chain(image_uris).collect()
    });
    let matched = payload
        .get(MATCHED)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|root| MatchedElement::from_root(root, attachment_key.as_deref()))
        .collect();
    Some(SearchHit {
        score,
        level,
        item_key: text_at("/zotero/parent_item/key")?,
        title: text_at("/zotero/parent_item/title"),
        creators: list_at("/zotero/parent_item/creators"),
        year: payload.pointer("/zotero/parent_item/year").and_then(Value::as_u64).and_then(|year| year.try_into().ok()),
        item_type: text_at("/zotero/parent_item/itemType"),
        doi: text_at("/zotero/parent_item/DOI"),
        citation_key: text_at("/zotero/parent_item/citationKey"),
        abstract_note: (level == Level::Document)
            .then(|| text_at("/zotero/parent_item/abstractNote"))
            .flatten()
            .filter(|text| !text.trim().is_empty()),
        attachment_key,
        heading_path: list_at("/chunk/heading_path"),
        pages,
        text: text_at("/chunk/text"),
        matched,
        resources,
        section: None,
        attachments: Vec::new(),
        attachment_md5: text_at("/zotero/attachment/md5").map(|md5| md5.to_ascii_lowercase()),
        references: payload
            .pointer("/chunk/references")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|reference| serde_json::from_value(reference.clone()).ok())
            .collect(),
        links: payload.get("links").and_then(|links| serde_json::from_value(links.clone()).ok()),
    })
}

/// The text a reranker sees of one candidate (a chunk or a document): the selected parts that are
/// present, joined by blank lines in the order of [`RerankText`].
pub(crate) fn rerank_text(payload: &Value, parts: &[RerankText]) -> String {
    let text_at = |pointer: &str| payload.pointer(pointer).and_then(Value::as_str).unwrap_or_default().trim();
    let lines_at = |pointer: &str, separator: &str| {
        let lines = payload.pointer(pointer).and_then(Value::as_array).into_iter().flatten();
        lines.filter_map(Value::as_str).collect::<Vec<_>>().join(separator)
    };
    let headings = lines_at("/chunk/heading_path", " > ");
    let descriptions = lines_at("/chunk/element_descriptions", "\n");
    parts
        .iter()
        .map(|part| match part {
            RerankText::Title => text_at("/zotero/parent_item/title"),
            RerankText::Abstract => text_at("/zotero/parent_item/abstractNote"),
            RerankText::Headings => headings.as_str(),
            RerankText::ElementDescriptions => descriptions.trim(),
            RerankText::Text => text_at("/chunk/text"),
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SearchError {
    #[error(transparent)]
    Embedding(#[from] EmbeddingError),
    #[error(transparent)]
    Qdrant(#[from] QdrantError),
    #[error(transparent)]
    Rerank(#[from] RerankError),
    #[error(
        "collection {collection:?} of index {index:?} does not exist; run `laboro index sync --all --index {index}` first"
    )]
    CollectionMissing {
        collection: String,
        index: String,
    },
    #[error("unknown retrieval profile {name:?}; configured profiles: {known}")]
    UnknownProfile {
        name: String,
        known: String,
    },
    #[error("the embedding endpoint returned no vector for the query")]
    NoVector,
    #[error("retrieval profile {profile:?} is unavailable: {reason}")]
    Unavailable {
        profile: String,
        reason: String,
    },
    #[error("{field:?} has no facets; facetable fields: {facetable}")]
    NotFacetable {
        field: String,
        facetable: String,
    },
}

impl SearchError {
    /// The embedding endpoint or the reranker answered 429 to the last of its retries.
    pub(crate) fn is_rate_limited(&self) -> bool {
        match self {
            Self::Embedding(error) => error.is_rate_limited(),
            Self::Rerank(error) => error.is_rate_limited(),
            _ => false,
        }
    }
}

/// The values of a filter field in a profile's index, with their counts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Facets {
    pub(crate) field: String,
    pub(crate) profile: String,
    pub(crate) index: String,
    /// The points counted: `document` (each count is a number of papers) or `chunk` (passages).
    pub(crate) counted: Level,
    /// What the counts mean, in words.
    pub(crate) note: String,
    /// Most frequent first, at most [`FACET_LIMIT`].
    pub(crate) values: Vec<FacetCount>,
    /// True when the field has more values than [`FACET_LIMIT`].
    pub(crate) truncated: bool,
}

/// One value of a facet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct FacetCount {
    pub(crate) value: Value,
    pub(crate) count: u64,
}

/// What a profile's query needs besides the profile: the query embedded once per endpoint (with
/// its `query_prefix`), the raw text for BM25 branches, the filters and the item restriction of
/// the documents stage.
pub(crate) struct QueryInputs<'a> {
    pub(crate) text: &'a str,
    /// Query embeddings by endpoint name.
    pub(crate) embedded: &'a BTreeMap<String, Vec<f32>>,
    pub(crate) filter: Option<&'a Filter>,
    /// Item keys returned by the documents stage; `None` without one.
    pub(crate) items: Option<&'a [String]>,
}

/// A branch over `vector` at `level`, restricted by the filters and the documents stage.
fn branch(
    profiles: &Profiles,
    vector: &str,
    level: Level,
    limit: u64,
    inputs: &QueryInputs<'_>,
) -> Result<Branch, SearchError> {
    let config = profiles.vectors.get(vector).ok_or(SearchError::NoVector)?;
    let input = match &config.kind {
        VectorKind::Dense {
            embedding,
        } => VectorValue::Dense(inputs.embedded.get(embedding).cloned().ok_or(SearchError::NoVector)?),
        VectorKind::Bm25(bm25) => VectorValue::Bm25 {
            text: inputs.text.to_owned(),
            config: bm25.clone(),
        },
    };
    let mut filter = inputs.filter.cloned().unwrap_or_default();
    filter.must.push(level_condition(level));
    if let Some(items) = inputs.items {
        filter.must.push(Condition::matches(ITEM_KEY, items.to_vec()));
    }
    Ok(Branch {
        vector: vector.to_owned(),
        input,
        filter: Some(filter),
        limit,
    })
}

/// The documents stage's query: the best `candidates` items by the document vector.
pub(crate) fn compile_documents(
    profiles: &Profiles,
    profile: &RetrievalProfile,
    inputs: &QueryInputs<'_>,
) -> Result<Option<PointQuery>, SearchError> {
    let Some(stage) = &profile.documents else {
        return Ok(None);
    };
    let inputs = QueryInputs {
        items: None,
        ..*inputs
    };
    Ok(Some(PointQuery {
        branches: vec![branch(profiles, &stage.vector, Level::Document, stage.candidates, &inputs)?],
        fusion: None,
        filter: None,
        limit: stage.candidates,
    }))
}

/// Whether `profile` searches equations, figures or tables, and so returns chunks grouped with the
/// elements that matched.
pub(crate) fn is_grouped(profile: &RetrievalProfile) -> bool {
    profile.prefetch.iter().any(|prefetch| prefetch.level.is_element())
}

/// How many hits the profile's main query has to yield for `limit` hits: the rerank candidates
/// with a rerank stage.
fn wanted(profile: &RetrievalProfile, limit: u64) -> u64 {
    profile.rerank.as_ref().map_or(limit, |stage| stage.candidates.max(limit))
}

/// The profile's main query for `limit` hits: one branch per prefetch with `max(candidates,
/// limit)` results, fused when there are several. With a rerank
/// stage the query returns the rerank candidates instead. A profile that searches elements asks for
/// every fused point instead (the sum of the branch limits) and is not grouped by Qdrant: Laboro
/// groups the points by chunk ([`group_by_chunk`]).
pub(crate) fn compile(
    profiles: &Profiles,
    profile: &RetrievalProfile,
    inputs: &QueryInputs<'_>,
    limit: u64,
) -> Result<PointQuery, SearchError> {
    let wanted = wanted(profile, limit);
    let branches = profile
        .prefetch
        .iter()
        .map(|prefetch| branch(profiles, &prefetch.vector, prefetch.level, prefetch.candidates.max(wanted), inputs))
        .collect::<Result<Vec<_>, _>>()?;
    let grouped = is_grouped(profile);
    let limit = if grouped {
        branches.iter().map(|branch| branch.limit).sum()
    } else {
        wanted
    };
    Ok(PointQuery {
        branches,
        fusion: profile.fusion.clone(),
        filter: None,
        limit,
    })
}

/// The fused points (best first) grouped by `index.chunk_id`, in the order of each group's best
/// point, with at most [`GROUP_SIZE`] points per group. Points without a chunk ID are left out.
///
/// Qdrant's own grouping (`/points/query/groups`) cannot do this: on a fusion query it fuses again
/// for every group it adds, with the groups found so far filtered out of the prefetches, so its
/// scores and order are not those of the fused list (seen on Qdrant 1.20.3).
pub(crate) fn group_by_chunk(points: Vec<(f32, Value)>) -> Vec<Vec<(f32, Value)>> {
    let mut groups: Vec<Vec<(f32, Value)>> = Vec::new();
    let mut positions: BTreeMap<String, usize> = BTreeMap::new();
    for point in points {
        let Some(id) = chunk_id(&point.1).map(str::to_owned) else {
            continue;
        };
        let position = *positions.entry(id).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        if let Some(group) = groups.get_mut(position).filter(|group| group.len() < GROUP_SIZE as usize) {
            group.push(point);
        }
    }
    groups
}

fn chunk_id(payload: &Value) -> Option<&str> {
    payload.pointer("/index/chunk_id").and_then(Value::as_str)
}

fn is_chunk(payload: &Value) -> bool {
    payload.pointer("/index/level").and_then(Value::as_str) == Some(Level::Chunk.as_str())
}

/// The chunk IDs of the groups whose chunk is not among their points.
pub(crate) fn missing_chunks(groups: &[Vec<(f32, Value)>]) -> Vec<String> {
    groups
        .iter()
        .filter(|group| !group.iter().any(|(_, payload)| is_chunk(payload)))
        .filter_map(|group| group.first().and_then(|(_, payload)| chunk_id(payload)).map(str::to_owned))
        .collect()
}

/// One candidate per group, best first: the group's chunk (from its points, else from `parents`,
/// the chunk payloads fetched by ID) scored by the group's best point, with the element roots of
/// its element points under `matched`. A group whose chunk is not found is dropped, and with
/// `by_item` so is every group after the first of an item.
pub(crate) fn chunk_candidates(groups: Vec<Vec<(f32, Value)>>, parents: &[Value]) -> Vec<(f32, Value)> {
    let mut candidates = Vec::with_capacity(groups.len());
    for group in groups {
        let Some(score) = group.first().map(|(score, _)| *score) else {
            continue;
        };
        let (chunks, elements): (Vec<_>, Vec<_>) = group.into_iter().partition(|(_, payload)| is_chunk(payload));
        let wanted = elements.first().and_then(|(_, payload)| chunk_id(payload)).map(str::to_owned);
        let found = chunks.into_iter().next().map(|(_, payload)| payload).or_else(|| {
            let wanted = wanted.as_deref()?;
            parents.iter().find(|payload| chunk_id(payload) == Some(wanted)).cloned()
        });
        let Some(mut chunk) = found else {
            continue;
        };
        let matched: Vec<Value> =
            elements.into_iter().filter_map(|(_, mut payload)| payload.get_mut("element").map(Value::take)).collect();
        if let (Some(object), false) = (chunk.as_object_mut(), matched.is_empty()) {
            object.insert(MATCHED.into(), Value::Array(matched));
        }
        candidates.push((score, chunk));
    }
    candidates
}

/// The hits of one search and what its model requests spent.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Searched {
    pub(crate) hits: Vec<SearchHit>,
    /// Keyed by the profile, its index and the endpoint or reranker.
    pub(crate) spent: Ledger,
    /// The profile's relevance threshold, when it has one, and how many reranked hits it dropped.
    pub(crate) threshold: Option<Threshold>,
}

/// A relevance threshold applied to reranked hits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Threshold {
    pub(crate) min_relevance: f32,
    pub(crate) dropped: usize,
}

impl Searched {
    /// When the threshold dropped every hit, says so: `no passage reached relevance 0.4 with
    /// profile NAME`. An empty result is then an answer (nothing relevant), not a failure.
    pub(crate) fn abstention(&self, profile: &str) -> Option<String> {
        let threshold = self.threshold.filter(|threshold| threshold.dropped > 0 && self.hits.is_empty())?;
        Some(format!("no passage reached relevance {} with profile {profile}", threshold.min_relevance))
    }
}

/// The rerank stage: the best `limit` of `points` by the reranker's score, best first and scored
/// by it, without those below the stage's threshold; what the request spent; the threshold applied.
async fn rerank(
    reranker: &RerankClient,
    stage: &RerankStage,
    query: &str,
    points: Vec<(f32, Value)>,
    limit: u64,
) -> Result<(Vec<(f32, Value)>, Tally, Option<Threshold>), RerankError> {
    let documents: Vec<String> = points.iter().map(|(_, payload)| rerank_text(payload, &stage.text)).collect();
    let (ranked, tally) = reranker.rerank(query, &documents, usize::try_from(limit).unwrap_or(usize::MAX)).await?;
    let mut slots: Vec<Option<(f32, Value)>> = points.into_iter().map(Some).collect();
    let mut reranked: Vec<(f32, Value)> = ranked
        .into_iter()
        .filter_map(|(at, score)| slots.get_mut(at)?.take().map(|(_, payload)| (score, payload)))
        .collect();
    let threshold = stage.min_relevance.map(|min_relevance| {
        let before = reranked.len();
        reranked.retain(|(score, _)| *score >= min_relevance);
        Threshold {
            min_relevance,
            dropped: before - reranked.len(),
        }
    });
    Ok((reranked, tally, threshold))
}

/// Runs retrieval profiles: embeds the query once per endpoint the profile uses, runs the
/// documents stage and the main query, and reranks.
pub(crate) struct Searcher {
    profiles: Profiles,
    /// The Qdrant connection; each profile queries its index's collection on it.
    store: QdrantStore,
    /// Clients of the embedding endpoints the profiles use, by endpoint name.
    embedders: BTreeMap<String, EmbeddingClient>,
    /// Clients of the rerankers the profiles use, by reranker name.
    rerankers: BTreeMap<String, RerankClient>,
    /// Profiles that cannot run, with why (an endpoint's or reranker's API key is not set).
    unavailable: BTreeMap<String, String>,
}

impl Searcher {
    pub(crate) fn new(
        profiles: Profiles,
        store: QdrantStore,
        embedders: BTreeMap<String, EmbeddingClient>,
        rerankers: BTreeMap<String, RerankClient>,
    ) -> Self {
        Self {
            profiles,
            store,
            embedders,
            rerankers,
            unavailable: BTreeMap::new(),
        }
    }

    /// Marks profiles that cannot run, with why.
    pub(crate) fn with_unavailable(mut self, unavailable: BTreeMap<String, String>) -> Self {
        self.unavailable = unavailable;
        self
    }

    pub(crate) fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// The profiles that cannot run, with why.
    pub(crate) fn unavailable(&self) -> &BTreeMap<String, String> {
        &self.unavailable
    }

    /// The named profile, or the default one.
    pub(crate) fn profile(&self, name: Option<&str>) -> Result<&RetrievalProfile, SearchError> {
        let retrieval = self.profiles.retrieval.as_ref();
        let name = name.or(retrieval.map(|retrieval| retrieval.default.as_str())).unwrap_or_default();
        self.profiles.profile(name).ok_or_else(|| SearchError::UnknownProfile {
            name: name.to_owned(),
            known: retrieval
                .map(|retrieval| retrieval.profiles.keys().cloned().collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
        })
    }

    /// The parent item of each of `attachments` that has chunk points in an index that one of
    /// `profiles` searches.
    pub(crate) async fn attachment_parents(
        &self,
        profiles: &[String],
        attachments: &[String],
    ) -> Result<BTreeMap<String, String>, SearchError> {
        let mut collections = std::collections::BTreeSet::new();
        for name in profiles {
            let profile = self.profile(Some(name))?;
            if let Some(index) = self.profiles.indexes.get(&profile.index) {
                collections.insert(index.collection.as_str());
            }
        }
        let mut parents = BTreeMap::new();
        for collection in collections {
            let store = self.store.for_collection(collection);
            if store.collection_exists().await? {
                parents.extend(store.attachment_parents(attachments).await?);
            }
        }
        Ok(parents)
    }

    /// The endpoints whose query embedding `profile` needs.
    fn endpoints(&self, profile: &RetrievalProfile) -> Vec<String> {
        let vectors = profile
            .prefetch
            .iter()
            .map(|prefetch| prefetch.vector.as_str())
            .chain(profile.documents.as_ref().map(|stage| stage.vector.as_str()));
        let mut endpoints: Vec<String> = vectors
            .filter_map(|vector| match &self.profiles.vectors.get(vector)?.kind {
                VectorKind::Dense {
                    embedding,
                } => Some(embedding.clone()),
                VectorKind::Bm25(_) => None,
            })
            .collect();
        endpoints.sort();
        endpoints.dedup();
        endpoints
    }

    /// The query embedded by each endpoint, with that endpoint's query prefix; what each request
    /// spent is recorded in `spent` under `profile`.
    async fn embed_query(
        &self,
        query: &str,
        profile: &RetrievalProfile,
        spent: &mut Ledger,
    ) -> Result<BTreeMap<String, Vec<f32>>, SearchError> {
        let endpoints = self.endpoints(profile);
        let requests = endpoints.iter().map(|name| async move {
            let (Some(config), Some(client)) = (self.profiles.embeddings.get(name), self.embedders.get(name)) else {
                return Err(SearchError::NoVector);
            };
            let text = format!("{}{query}", config.query_prefix);
            let embedded = client.embed(&[text]).await?;
            let vector = embedded.vectors.into_iter().next().ok_or(SearchError::NoVector)?;
            Ok((name.clone(), config.model.clone(), vector, embedded.spent))
        });
        let mut vectors = BTreeMap::new();
        for (name, model, vector, tally) in try_join_all(requests).await? {
            spent.record(search_key(profile, Kind::Embedding, &name, &model), &tally);
            vectors.insert(name, vector);
        }
        Ok(vectors)
    }

    /// The values of filter field `name` in the index of `profile` (default `[retrieval].default`)
    /// with their counts: over document points when the index has them and the field is on them,
    /// otherwise over chunks; with `collections`, only of items in one of them.
    pub(crate) async fn facets(
        &self,
        name: &str,
        profile: Option<&str>,
        collections: Option<&[String]>,
    ) -> Result<Facets, SearchError> {
        let field =
            filter::field(name).filter(|field| field.kind.is_facetable()).ok_or_else(|| SearchError::NotFacetable {
                field: name.to_owned(),
                facetable: filter::names(|field| field.kind.is_facetable()),
            })?;
        let profile = self.profile(profile)?;
        let index = self.profiles.indexes.get(&profile.index).ok_or_else(|| SearchError::UnknownProfile {
            name: profile.name.clone(),
            known: String::new(),
        })?;
        let store = self.store.for_collection(&index.collection);
        if !store.collection_exists().await? {
            return Err(SearchError::CollectionMissing {
                collection: index.collection.clone(),
                index: index.name.clone(),
            });
        }
        let has_documents = index
            .vectors
            .iter()
            .any(|vector| self.profiles.vectors.get(vector).is_some_and(|config| config.level() == Level::Document));
        let (counted, note) = if has_documents && field.levels == Levels::All {
            (Level::Document, "counts are papers (document points)".to_owned())
        } else if has_documents {
            (Level::Chunk, format!("counts are passages (chunk points): {name} is not on document points"))
        } else {
            (Level::Chunk, "counts are passages (chunk points): the index has no document points".to_owned())
        };
        let key = field.paths.first().copied().unwrap_or_default();
        let conditions = std::iter::once(level_condition(counted)).chain(collections.map(scope_condition));
        let mut found = store.facet(key, Filter::must(conditions), FACET_LIMIT + 1).await?;
        let truncated = found.len() as u64 > FACET_LIMIT;
        found.truncate(FACET_LIMIT as usize);
        Ok(Facets {
            field: name.to_owned(),
            profile: profile.name.clone(),
            index: index.name.clone(),
            counted,
            note,
            values: found
                .into_iter()
                .map(|(value, count)| FacetCount {
                    value,
                    count,
                })
                .collect(),
            truncated,
        })
    }

    /// Hits of the profile (default `[retrieval].default`), best first, at most `limit`, and what
    /// the search spent.
    pub(crate) async fn search(
        &self,
        query: &str,
        limit: u64,
        filters: &SemanticFilters,
        profile: Option<&str>,
    ) -> Result<Searched, SearchError> {
        let profile = self.profile(profile)?;
        if let Some(reason) = self.unavailable.get(&profile.name) {
            return Err(SearchError::Unavailable {
                profile: profile.name.clone(),
                reason: reason.clone(),
            });
        }
        let index = self.profiles.indexes.get(&profile.index).ok_or_else(|| SearchError::UnknownProfile {
            name: profile.name.clone(),
            known: String::new(),
        })?;
        let store = self.store.for_collection(&index.collection);
        if !store.collection_exists().await? {
            return Err(SearchError::CollectionMissing {
                collection: index.collection.clone(),
                index: index.name.clone(),
            });
        }
        let mut spent = Ledger::default();
        let embedded = self.embed_query(query, profile, &mut spent).await?;
        let filter = build_filter(filters);
        let mut inputs = QueryInputs {
            text: query,
            embedded: &embedded,
            filter: filter.as_ref(),
            items: None,
        };
        let items: Option<Vec<String>> = match compile_documents(&self.profiles, profile, &inputs)? {
            Some(documents) => {
                let found = store.query(&documents).await?;
                let keys: Vec<String> = found
                    .iter()
                    .filter_map(|(_, payload)| payload.pointer("/zotero/parent_item/key")?.as_str().map(str::to_owned))
                    .collect();
                if keys.is_empty() {
                    return Ok(Searched {
                        spent,
                        ..Searched::default()
                    });
                }
                Some(keys)
            }
            None => None,
        };
        inputs.items = items.as_deref();
        let main = compile(&self.profiles, profile, &inputs, limit)?;
        let mut points = store.query(&main).await?;
        if is_grouped(profile) {
            let mut groups = group_by_chunk(points);
            groups.truncate(usize::try_from(wanted(profile, limit)).unwrap_or(usize::MAX));
            let parents = store.retrieve(&missing_chunks(&groups)).await?;
            points = chunk_candidates(groups, &parents);
        }
        let mut threshold = None;
        if let Some(stage) = &profile.rerank {
            let reranker = self.rerankers.get(&stage.reranker).ok_or_else(|| {
                SearchError::Rerank(RerankError::Transport(format!("reranker {:?} has no client", stage.reranker)))
            })?;
            let (reranked, tally, applied) = rerank(reranker, stage, query, points, limit).await?;
            let model = self.profiles.rerankers.get(&stage.reranker).map(|config| config.model.as_str());
            spent.record(search_key(profile, Kind::Rerank, &stage.reranker, model.unwrap_or_default()), &tally);
            points = reranked;
            threshold = applied;
        }
        points.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(Searched {
            hits: points.iter().filter_map(|(score, payload)| hit_from_payload(*score, payload)).collect(),
            spent,
            threshold,
        })
    }
}

/// The ledger key of a search request of `profile`.
fn search_key(profile: &RetrievalProfile, kind: Kind, endpoint: &str, model: &str) -> Key {
    Key {
        profile: Some(profile.name.clone()),
        index: Some(profile.index.clone()),
        kind,
        endpoint: endpoint.to_owned(),
        model: model.to_owned(),
        ..Key::default()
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

    #[test]
    fn the_callers_filter_is_one_condition_beside_the_bibliography_exclusion() {
        let checked = crate::semantic::filter::check(&json!({
            "should": [{"key": "tags", "match": {"value": "ml"}}, {"key": "year", "range": {"gte": 2020}}],
            "must_not": [{"key": "tags", "match": {"value": "survey"}}]
        }))
        .expect("valid");
        let filters = SemanticFilters {
            filter: Some(checked.clone()),
            ..Default::default()
        };
        let expected = Filter {
            must: vec![Condition::from(checked.filter().clone())],
            must_not: vec![Condition::matches("chunk.bibliography", true)],
            ..Default::default()
        };
        assert_eq!(build_filter(&filters), Some(expected));
        let empty = crate::semantic::filter::check(&json!({})).expect("valid");
        let included = SemanticFilters {
            filter: Some(empty),
            include_bibliography: true,
            collections: None,
        };
        assert_eq!(build_filter(&included), None, "an empty filter constrains nothing");
    }

    #[test]
    fn a_scope_is_a_collections_condition_beside_the_callers_filter() {
        let checked =
            crate::semantic::filter::check(&json!({"must": [{"key": "year", "range": {"gte": 2020}}]})).expect("valid");
        let scope = vec!["COLL0001".to_owned(), "COLL0002".to_owned()];
        let filters = SemanticFilters {
            filter: Some(checked.clone()),
            include_bibliography: true,
            collections: Some(scope.clone()),
        };
        let expected = Filter {
            must: vec![
                Condition::from(checked.filter().clone()),
                Condition::matches("zotero.parent_item.collections", scope),
            ],
            ..Default::default()
        };
        assert_eq!(build_filter(&filters), Some(expected));
    }

    #[test]
    fn hit_is_built_from_the_payload_alone() {
        let payload = json!({
            "zotero": {
                "parent_item": {"key": "ABCD2345", "title": "A Paper", "creators": ["Lovelace, Ada"],
                                "year": 2019, "itemType": "journalArticle", "DOI": "10.1/x",
                                "citationKey": "lovelace2019"},
                "attachment": {"key": "ATTACH01"}
            },
            "chunk": {"text": "Body text.", "heading_path": ["2 Methods"], "pages": [3, 4],
                      "images": ["images/a.png", "data/odd.png"],
                      "references": [{"kind": "equation", "label": "3", "page": 2, "text": "x = y"},
                                     {"kind": "unknown", "label": "9", "page": 1, "text": "skipped"}]},
            "index": {"fingerprint": "x"},
            "links": {"item": "zotero://select/library/items/ABCD2345",
                      "pdf": "zotero://open-pdf/library/items/ATTACH01",
                      "pages": ["zotero://open-pdf/library/items/ATTACH01?page=3",
                                "zotero://open-pdf/library/items/ATTACH01?page=4"]}
        });
        let hit = hit_from_payload(0.75, &payload).expect("hit");
        assert_eq!(
            serde_json::to_value(&hit).expect("serializes"),
            json!({
                "score": 0.75, "level": "chunk", "item_key": "ABCD2345", "attachment_key": "ATTACH01",
                "heading_path": ["2 Methods"], "pages": [3, 4], "text": "Body text.",
                "resources": ["laboro://attachments/ATTACH01/pages/3", "laboro://attachments/ATTACH01/pages/4",
                              "laboro://attachments/ATTACH01/images/a.png"],
                "references": [{"kind": "equation", "label": "3", "page": 2, "text": "x = y"}],
                "links": {"item": "zotero://select/library/items/ABCD2345",
                          "pdf": "zotero://open-pdf/library/items/ATTACH01",
                          "pages": ["zotero://open-pdf/library/items/ATTACH01?page=3",
                                    "zotero://open-pdf/library/items/ATTACH01?page=4"]}
            })
        );
        assert_eq!(
            serde_json::to_value(hit_items(std::slice::from_ref(&hit))).expect("serializes"),
            json!({"ABCD2345": {"title": "A Paper", "creators": ["Lovelace, Ada"], "year": 2019,
                                "item_type": "journalArticle", "DOI": "10.1/x", "citation_key": "lovelace2019"}})
        );
        let sparse = hit_from_payload(0.5, &json!({"zotero": {"parent_item": {"key": "K"}}})).expect("hit");
        assert_eq!((sparse.title, sparse.year, sparse.text), (None, None, None));
        assert!(sparse.resources.is_empty(), "no attachment key, no resource links");
        assert!(sparse.references.is_empty());
        assert!(sparse.links.is_none(), "points indexed before links have none");
        assert!(hit_from_payload(0.5, &json!({"chunk": {"text": "orphan"}})).is_none());
    }

    #[test]
    fn grouped_chunks_carry_the_elements_that_matched() {
        let parent = json!({"parent_item": {"key": "ABCD2345", "title": "A Paper"}, "attachment": {"key": "ATT12345"}});
        let chunk = |id: &str, item: &str| {
            json!({
                "zotero": {"parent_item": {"key": item}, "attachment": {"key": "ATT12345"}},
                "chunk": {"text": format!("Chunk {id}."), "heading_path": ["3 Results"], "pages": [4],
                          "element_descriptions": ["Figure 5: Plots the error.", "Equation (2): The loss."]},
                "index": {"level": "chunk", "chunk_id": id}
            })
        };
        let figure = json!({
            "zotero": parent,
            "element": {"kind": "figure", "labels": ["5"], "content": "Figure 5. Errors.", "page": 4,
                        "image": "images/fig5.jpg", "heading_path": ["3 Results"], "ordinal": 2,
                        "bbox": [0.1, 0.2, 0.9, 0.6]},
            "index": {"level": "figure", "chunk_id": "c1"}
        });
        let equation = json!({
            "zotero": parent,
            "element": {"kind": "equation", "labels": ["2", "3"], "content": "a = b\nc = d", "page": 4,
                        "description": "The loss.", "ordinal": 0},
            "index": {"level": "equation", "chunk_id": "c2"}
        });
        assert!(hit_from_payload(0.5, &figure).is_none(), "elements are no hits of their own");
        let gone = json!({"element": {}, "index": {"level": "table", "chunk_id": "gone"}});
        let fused = vec![
            (0.9, figure.clone()),
            (0.8, equation.clone()),
            (0.7, chunk("c3", "K1")),
            (0.6, gone),
            (0.5, figure.clone()),
            (0.45, figure.clone()),
            (0.4, chunk("c1", "K1")),
            (0.3, json!({"chunk": {}, "index": {"level": "chunk"}})),
        ];
        let groups = group_by_chunk(fused);
        let sizes: Vec<(f32, usize)> = groups.iter().map(|group| (group[0].0, group.len())).collect();
        assert_eq!(sizes, [(0.9, 3), (0.8, 1), (0.7, 1), (0.6, 1)], "in fused order, at most three points each");
        assert!(!groups[0].iter().any(|(_, payload)| is_chunk(payload)), "the chunk came fourth in its group");
        assert_eq!(missing_chunks(&groups), ["c1", "c2", "gone"], "fetched by ID in one call");
        let parents = [chunk("c2", "K2"), chunk("c1", "K1")];
        let candidates = chunk_candidates(groups, &parents);
        let ids: Vec<(f32, &str)> =
            candidates.iter().map(|(score, payload)| (*score, chunk_id(payload).unwrap_or_default())).collect();
        assert_eq!(ids, [(0.9, "c1"), (0.8, "c2"), (0.7, "c3")], "scored by the best point; unknown chunks dropped");
        let hit = hit_from_payload(0.9, &candidates[0].1).expect("hit");
        assert_eq!(
            serde_json::to_value(&hit.matched[0]).expect("json"),
            json!({"kind": "figure", "labels": ["5"], "content": "Figure 5. Errors.", "page": 4,
                   "image": "laboro://attachments/ATT12345/images/fig5.jpg"})
        );
        assert_eq!((hit.level, hit.text.as_deref()), (Level::Chunk, Some("Chunk c1.")));
        let equation_hit = hit_from_payload(0.8, &candidates[1].1).expect("hit");
        assert_eq!(equation_hit.matched[0].labels, ["2", "3"]);
        assert_eq!(equation_hit.matched[0].description.as_deref(), Some("The loss."));
        assert!(hit_from_payload(0.7, &candidates[2].1).expect("hit").matched.is_empty());

        assert_eq!(
            rerank_text(&candidates[0].1, &[RerankText::Headings, RerankText::ElementDescriptions, RerankText::Text]),
            "3 Results\n\nFigure 5: Plots the error.\nEquation (2): The loss.\n\nChunk c1."
        );
    }

    mod profiles {
        use std::collections::BTreeMap;

        use qdrant_client::qdrant::Condition;
        use serde_json::json;

        use super::super::*;
        use crate::semantic::embedding::EmbeddingConfig;
        use crate::semantic::mineru::chunker::ChunkingConfig;
        use crate::semantic::profiles::{
            Bm25Config, Composition, DocumentsStage, IndexConfig, Prefetch, RerankStage, VectorConfig,
        };
        use crate::semantic::qdrant::{Fusion, query_points};

        fn profiles() -> Profiles {
            let vector = |name: &str, kind: VectorKind, composition: Composition| {
                (
                    name.to_owned(),
                    VectorConfig {
                        name: name.into(),
                        kind,
                        composition,
                    },
                )
            };
            let chunk = || Composition::Chunk {
                blocks: None,
                context: Vec::new(),
            };
            let dense = |embedding: &str| VectorKind::Dense {
                embedding: embedding.into(),
            };
            Profiles {
                embeddings: BTreeMap::from([
                    ("qwen".to_owned(), EmbeddingConfig::for_test("http://localhost:1/v1", "q")),
                    ("other".to_owned(), EmbeddingConfig::for_test("http://localhost:2/v1", "o")),
                ]),
                vectors: BTreeMap::from([
                    vector("body", dense("qwen"), chunk()),
                    vector("keywords", VectorKind::Bm25(Bm25Config::default()), chunk()),
                    vector(
                        "equations",
                        VectorKind::Bm25(Bm25Config::default()),
                        Composition::Element {
                            level: Level::Equation,
                            parts: vec![crate::semantic::profiles::ElementPart::Content],
                            context: Vec::new(),
                        },
                    ),
                    vector(
                        "paper",
                        dense("other"),
                        Composition::Document {
                            fields: vec!["title".into()],
                        },
                    ),
                ]),
                indexes: BTreeMap::from([(
                    "main".to_owned(),
                    IndexConfig {
                        name: "main".into(),
                        collection: "c".into(),
                        vectors: vec!["body".into(), "keywords".into(), "equations".into(), "paper".into()],
                        chunking: ChunkingConfig::default(),
                    },
                )]),
                ..Profiles::default()
            }
        }

        fn profile(prefetch: &[(&str, u64, Level)]) -> RetrievalProfile {
            RetrievalProfile {
                name: "p".into(),
                description: "d".into(),
                index: "main".into(),
                prefetch: prefetch
                    .iter()
                    .map(|(vector, candidates, level)| Prefetch {
                        vector: (*vector).into(),
                        candidates: *candidates,
                        level: *level,
                    })
                    .collect(),
                fusion: (prefetch.len() > 1).then_some(Fusion::RRF),
                rerank: None,
                documents: None,
            }
        }

        fn embedded() -> BTreeMap<String, Vec<f32>> {
            BTreeMap::from([("qwen".to_owned(), vec![1.0, 0.0]), ("other".to_owned(), vec![0.0, 1.0])])
        }

        #[test]
        fn hybrid_profile_compiles_to_one_fused_query() {
            let profiles = profiles();
            let embedded = embedded();
            let tagged = crate::semantic::filter::check(&json!({"must": [{"key": "tags", "match": {"value": "ml"}}]}))
                .expect("valid");
            let filter = build_filter(&SemanticFilters {
                filter: Some(tagged.clone()),
                ..Default::default()
            });
            let inputs = QueryInputs {
                text: "attention",
                embedded: &embedded,
                filter: filter.as_ref(),
                items: None,
            };
            let hybrid = profile(&[("body", 50, Level::Chunk), ("keywords", 80, Level::Chunk)]);
            let query = compile(&profiles, &hybrid, &inputs, 10).expect("compiles");
            assert_eq!(query.limit, 10);
            assert_eq!(query.fusion, Some(Fusion::RRF));
            assert_eq!(query.branches.len(), 2);
            assert_eq!(query.branches[0].input, VectorValue::Dense(vec![1.0, 0.0]), "the qwen embedding");
            assert!(matches!(&query.branches[1].input, VectorValue::Bm25 { text, .. } if text == "attention"));
            assert_eq!(query.branches.iter().map(|branch| branch.limit).collect::<Vec<_>>(), [50, 80]);
            for branch in &query.branches {
                let filter = branch.filter.as_ref().expect("filtered");
                assert!(filter.must.contains(&Condition::from(tagged.filter().clone())));
                assert!(filter.must.contains(&level_condition(Level::Chunk)));
                assert_eq!(filter.must_not, vec![Condition::matches("chunk.bibliography", true)]);
            }
            let request = query_points("c", &query);
            let using = request.prefetch.iter().map(|prefetch| prefetch.using.as_deref()).collect::<Vec<_>>();
            assert_eq!(using, [Some("body"), Some("keywords")]);
            assert!(format!("{:?}", request.prefetch[1].query).contains("qdrant/bm25"), "{request:?}");
            assert!(format!("{:?}", request.query).contains("Rrf"), "{request:?}");
            assert_eq!((request.using, request.limit), (None, Some(10)));

            let big = compile(&profiles, &hybrid, &inputs, 100).expect("compiles");
            assert_eq!(
                big.branches.iter().map(|branch| branch.limit).collect::<Vec<_>>(),
                [100, 100],
                "max(candidates, limit)"
            );
        }

        #[test]
        fn element_prefetches_ask_for_every_fused_point() {
            let profiles = profiles();
            let embedded = embedded();
            let inputs = QueryInputs {
                text: "loss",
                embedded: &embedded,
                filter: None,
                items: None,
            };
            let with_equations = profile(&[
                ("body", 50, Level::Chunk),
                ("keywords", 50, Level::Chunk),
                ("equations", 30, Level::Equation),
            ]);
            assert!(is_grouped(&with_equations) && !is_grouped(&profile(&[("body", 50, Level::Chunk)])));
            let query = compile(&profiles, &with_equations, &inputs, 10).expect("compiles");
            assert_eq!(query.limit, 130, "every fused point, grouped by chunk in Laboro");
            let levels: Vec<_> =
                query.branches.iter().map(|branch| branch.filter.as_ref().map(|f| f.must.clone())).collect();
            assert_eq!(levels[2], Some(vec![level_condition(Level::Equation)]), "each branch keeps its level");
        }

        #[test]
        fn single_prefetch_queries_its_vector_directly() {
            let profiles = profiles();
            let embedded = embedded();
            let inputs = QueryInputs {
                text: "q",
                embedded: &embedded,
                filter: None,
                items: None,
            };
            let papers = profile(&[("paper", 50, Level::Document)]);
            let query = compile(&profiles, &papers, &inputs, 5).expect("compiles");
            assert_eq!(query.fusion, None);
            assert_eq!(query.branches[0].input, VectorValue::Dense(vec![0.0, 1.0]), "the other endpoint");
            assert_eq!(
                query.branches[0].filter.as_ref().map(|filter| filter.must.clone()),
                Some(vec![level_condition(Level::Document)])
            );
            let request = query_points("c", &query);
            assert_eq!(request.using.as_deref(), Some("paper"));
            assert_eq!(request.limit, Some(5));
            assert!(request.prefetch.is_empty());
        }

        #[test]
        fn documents_stage_restricts_the_main_query_to_its_items() {
            let profiles = profiles();
            let embedded = embedded();
            let in_papers = RetrievalProfile {
                documents: Some(DocumentsStage {
                    vector: "paper".into(),
                    candidates: 10,
                }),
                ..profile(&[("body", 50, Level::Chunk)])
            };
            let mut inputs = QueryInputs {
                text: "q",
                embedded: &embedded,
                filter: None,
                items: None,
            };
            let documents = compile_documents(&profiles, &in_papers, &inputs).expect("compiles").expect("a stage");
            assert_eq!(documents.limit, 10);
            assert_eq!(documents.branches[0].vector, "paper");
            assert_eq!(
                documents.branches[0].filter.as_ref().map(|filter| filter.must.clone()),
                Some(vec![level_condition(Level::Document)])
            );
            let items = vec!["ITEM0001".to_owned(), "ITEM0002".to_owned()];
            inputs.items = Some(&items);
            let main = compile(&profiles, &in_papers, &inputs, 10).expect("compiles");
            let must = main.branches[0].filter.as_ref().map(|filter| filter.must.clone()).unwrap_or_default();
            assert!(must.contains(&Condition::matches("zotero.parent_item.key", items.clone())), "{must:?}");
            assert!(
                compile_documents(&profiles, &profile(&[("body", 5, Level::Chunk)]), &inputs).expect("ok").is_none()
            );
        }

        #[test]
        fn rerank_fetches_its_candidates_and_sees_the_selected_text() {
            let profiles = profiles();
            let embedded = embedded();
            let inputs = QueryInputs {
                text: "q",
                embedded: &embedded,
                filter: None,
                items: None,
            };
            let reranked = RetrievalProfile {
                rerank: Some(RerankStage {
                    reranker: "bge".into(),
                    candidates: 40,
                    text: vec![RerankText::Title, RerankText::Headings, RerankText::Text],
                    min_relevance: None,
                }),
                ..profile(&[("body", 20, Level::Chunk)])
            };
            let query = compile(&profiles, &reranked, &inputs, 10).expect("compiles");
            assert_eq!((query.limit, query.branches[0].limit), (40, 40));
            let payload = json!({"zotero": {"parent_item": {"title": "A Paper", "abstractNote": "Abs."}},
                                 "chunk": {"heading_path": ["2 Methods", "2.1 Data"], "text": "Body."}});
            assert_eq!(
                rerank_text(&payload, &[RerankText::Title, RerankText::Headings, RerankText::Text]),
                "A Paper\n\n2 Methods > 2.1 Data\n\nBody."
            );
            assert_eq!(rerank_text(&payload, &[RerankText::Title, RerankText::Abstract]), "A Paper\n\nAbs.");
        }

        #[tokio::test]
        async fn rerank_threshold_drops_weak_hits_and_says_when_none_is_left() {
            use httpmock::prelude::*;

            use crate::semantic::rerank::{RerankApi, RerankerConfig};
            use crate::semantic::usage::Prices;

            let server = MockServer::start();
            server.mock(|when, then| {
                when.method(POST).path("/v1/rerank");
                then.status(200).json_body(json!({"results": [
                    {"index": 2, "relevance_score": 0.8}, {"index": 0, "relevance_score": 0.5},
                    {"index": 1, "relevance_score": 0.2}]}));
            });
            let config = RerankerConfig {
                api: RerankApi::Cohere,
                base_url: server.url("/v1").parse().expect("url"),
                model: "bge".into(),
                api_key_env: None,
                concurrency: 1,
                prices: Prices::default(),
                min_relevance: None,
            };
            let client = RerankClient::new(&config, None).expect("client");
            let points = || -> Vec<(f32, Value)> {
                (0..3).map(|n| (0.1, json!({"zotero": {"parent_item": {"key": format!("K{n}")}}}))).collect()
            };
            let stage = |min_relevance| RerankStage {
                reranker: "bge".into(),
                candidates: 3,
                text: vec![RerankText::Title],
                min_relevance,
            };
            let keys = |points: &[(f32, Value)]| -> Vec<(f32, String)> {
                points
                    .iter()
                    .map(|(score, payload)| {
                        (*score, payload["zotero"]["parent_item"]["key"].as_str().unwrap_or("").into())
                    })
                    .collect()
            };

            let (kept, spent, threshold) =
                rerank(&client, &stage(Some(0.4)), "q", points(), 10).await.expect("reranks");
            assert_eq!(keys(&kept), [(0.8, "K2".to_owned()), (0.5, "K0".to_owned())]);
            assert_eq!(
                threshold,
                Some(Threshold {
                    min_relevance: 0.4,
                    dropped: 1
                })
            );
            assert_eq!(spent.total().requests, 1);
            let partial = Searched {
                hits: kept.iter().filter_map(|(score, payload)| hit_from_payload(*score, payload)).collect(),
                threshold,
                ..Searched::default()
            };
            assert_eq!(partial.abstention("strict"), None, "some hits are left");

            let (kept, _, threshold) = rerank(&client, &stage(Some(0.9)), "q", points(), 10).await.expect("reranks");
            assert!(kept.is_empty());
            let empty = Searched {
                threshold,
                ..Searched::default()
            };
            let abstention = empty.abstention("strict").expect("an abstention");
            assert!(abstention.contains("0.9") && abstention.contains("strict"), "{abstention}");

            let (kept, _, threshold) = rerank(&client, &stage(None), "q", points(), 10).await.expect("reranks");
            assert_eq!((kept.len(), threshold), (3, None), "no threshold, every reranked hit");
            assert_eq!(Searched::default().abstention("p"), None, "nothing found is not an abstention");
        }
    }
}
