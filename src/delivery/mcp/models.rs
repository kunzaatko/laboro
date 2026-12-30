//! MCP request/response model types.
//!
//! This module owns the MCP-specific data models: the v1 structured output
//! envelope types and every tool's request-parameter and response-result
//! structs. It contains no handler logic and no transport code — it only
//! defines the concrete wire types shared by [`super::tools`] handlers.
//!
//! ## Dependency direction
//!
//! These types depend only on the curated Zotero contracts
//! ([`crate::zotero`]) for domain values (items, collections, tags,
//! operations, partial failures, library identity). They never import
//! generated SDK types or the driver internals — consistent with the delivery
//! boundary (design decisions #3/#4).
// =========================================================================
// v1 structured output envelope types
// =========================================================================
//
// All types in this section are `pub(crate)` — they are internal
// implementation details shared between the MCP handlers and the read/write
// services. Only `LaboroServer` is the genuine public API boundary.

/// Where a write went: the library, the API written to and the library version after it.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ToolContext {
    /// The active Zotero library identity.
    pub library: LibraryIdentity,
    /// The API written to: `local-api` or `web-api`.
    pub source: String,
    /// The library version after the write, when Zotero reports it.
    pub library_version: Option<i64>,
}

/// Active Zotero library identity for tool-result `context`.
///
/// Re-exported from the shared driver so the MCP result envelopes and the
/// driver's client/selection layer share one canonical type (serialized with
/// the `type`/`id` wire shape).
pub(crate) use crate::zotero::LibraryIdentity;

/// Pagination metadata for paginated read results.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct PageInfo {
    /// Position of the first returned result in the whole result set.
    pub offset: u64,
    /// Number of results returned in this page.
    pub returned: usize,
    /// Number of results in the whole result set, when Zotero reports it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The `offset` of the next page; absent at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u64>,
}

/// A partial failure for a single item or operation.
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported for the
/// MCP result envelopes.
pub(crate) use crate::zotero::PartialFailure;

/// Fields common to every read result, flattened into each result struct.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct Envelope {
    /// What the call did, in one line.
    pub summary: String,
    /// Non-fatal warnings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Items or operations that did not succeed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub partial_failures: Vec<PartialFailure>,
}

impl Envelope {
    /// An envelope without warnings or partial failures.
    pub(crate) fn new(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        }
    }
}

/// The envelope of the tools that can write: a read's, and where a write went.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct WriteEnvelope {
    #[serde(flatten)]
    pub envelope: Envelope,
    /// Where the write went; absent when nothing was written (a preview).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<ToolContext>,
}

/// Result for the write tools: the common envelope plus per-operation outcomes.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct WriteResultEnvelope {
    #[serde(flatten)]
    pub envelope: WriteEnvelope,
    /// Per-operation outcomes.
    pub results: Vec<crate::zotero::WriteOutcome>,
}

// -------------------------------------------------------------------------
// Per-tool read result structs (spec: each tool has a specific primary field)
// -------------------------------------------------------------------------

/// Result for `zotero_search_items`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct SearchItemsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub items: Vec<super::summary::ItemSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
}

/// Result for `zotero_get_items`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct GetItemsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub items: Vec<super::summary::ItemDetail>,
}

/// Result for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ListCollectionsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    /// The top-level collections (or the requested collection) with their subcollections.
    pub collections: Vec<super::summary::CollectionNode>,
}

/// Result for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ListTagsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub tags: Vec<crate::zotero::Tag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
}

/// Result for `zotero_semantic_search`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct SemanticSearchResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    /// Matching chunks or papers, best score first.
    pub hits: Vec<crate::semantic::search::SearchHit>,
    /// The hits' items by item key, each once.
    pub items: std::collections::BTreeMap<String, crate::semantic::search::HitItem>,
}

/// What `zotero_read_document` returned, with the part's text.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ReadDocumentResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub document: DocumentRead,
}

/// What was read, and where the text continues.
#[derive(Debug, Clone, Default, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct DocumentRead {
    /// A `uri` read: the URI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// The attachment read (a regular item's key reads its first PDF); absent when none was found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<DocumentPart>,
    /// Characters of the part's whole text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_chars: Option<usize>,
    /// The character the returned text starts at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Pass it as `offset` to read on; absent when the text is complete.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    /// Part `pages`: the pages the text holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<PageRange>,
    /// Part `pages`: pass it as `pages.start` to read on; absent at the end of the range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
    /// The text read, as Markdown; absent when nothing was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

// =========================================================================
// v1 tool parameter structs
// =========================================================================
//
// Per the v1 contract, NO tool parameter includes `library_id` or
// `library_type` — the active library is sourced from configuration.
// Each struct has the spec-required top-level field shape. Sub-fields use
// basic types or enums for now; Group 2/3 will flesh out full validation.

// --- Shared sub-structs ---

/// Sort direction.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SortDirection {
    Asc,
    Desc,
}

/// Field to sort by.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SortField {
    #[serde(alias = "dateAdded", alias = "date_added_asc")]
    DateAdded,
    #[serde(alias = "dateModified", alias = "date_modified_asc")]
    DateModified,
    Title,
    Creator,
    ItemType,
    Date,
    Publisher,
    PublicationTitle,
    JournalAbbreviation,
    Language,
    Rights,
    LibraryCatalog,
    CallNumber,
    AccessDate,
}

impl SortField {
    /// Returns the Zotero API sort parameter string.
    pub(crate) fn as_api_str(&self) -> &'static str {
        match self {
            Self::DateAdded => "dateAdded",
            Self::DateModified => "dateModified",
            Self::Title => "title",
            Self::Creator => "creator",
            Self::ItemType => "itemType",
            Self::Date => "date",
            Self::Publisher => "publisher",
            Self::PublicationTitle => "publicationTitle",
            Self::JournalAbbreviation => "journalAbbreviation",
            Self::Language => "language",
            Self::Rights => "rights",
            Self::LibraryCatalog => "libraryCatalog",
            Self::CallNumber => "callNumber",
            Self::AccessDate => "accessDate",
        }
    }
}

/// Sort specification.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
pub(crate) struct Sort {
    /// Field to sort by.
    pub field: SortField,
    /// Sort direction.
    pub direction: SortDirection,
}

// --- Search items params ---

/// Search query text and mode.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchQuery {
    /// Search text.
    pub text: String,
    /// Search mode. `"title_creator_year"` (default) or `"everything"`.
    #[serde(default)]
    pub mode: SearchMode,
}

/// Zotero search mode.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SearchMode {
    #[default]
    TitleCreatorYear,
    Everything,
}

/// Filters for item search.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SearchFilters {
    /// Only items in this collection (collection key).
    pub collection_key: Option<String>,
    /// Items must have ALL of these tags.
    pub tags_all: Vec<String>,
    /// Items must have at least one of these tags.
    pub tags_any: Vec<String>,
    /// Restrict to these item types.
    pub item_types: Vec<String>,
    /// Include trashed items; not with `collection_key`.
    pub include_trashed: bool,
}

/// Which Zotero fields to add to each item: `true` for all of them, or a list of field names such
/// as `["volume", "pages", "publicationTitle"]`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum FieldSelection {
    All(bool),
    Named(Vec<String>),
}

impl Default for FieldSelection {
    fn default() -> Self {
        Self::All(false)
    }
}

impl FieldSelection {
    /// The selected fields of an item's Zotero data; `None` when none are asked for.
    pub(crate) fn select(&self, data: &impl serde::Serialize) -> Option<serde_json::Value> {
        let all = match self {
            Self::All(false) => return None,
            Self::Named(names) if names.is_empty() => return None,
            _ => serde_json::to_value(data).ok()?,
        };
        let Self::Named(names) = self else {
            return Some(all);
        };
        let serde_json::Value::Object(fields) = all else {
            return None;
        };
        Some(fields.into_iter().filter(|(name, _)| names.contains(name)).collect())
    }
}

/// Include expansions for search results.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SearchInclude {
    /// Add each item's Zotero data (`fields`): `true` for all, or the field names wanted.
    pub fields: FieldSelection,
}

/// Parameters for `zotero_search_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchItemsParams {
    pub query: SearchQuery,
    #[serde(default)]
    pub filters: SearchFilters,
    pub sort: Option<Sort>,
    /// Position of the first result to return (default 0); continue with `page.next_offset`.
    #[serde(default)]
    pub offset: u64,
    /// Results per page, 1-100 (default 50).
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub include: SearchInclude,
}

// --- Get items params ---

/// Zotero full-text mode (owned by [`crate::zotero::contracts`]).
pub(crate) use crate::zotero::FulltextMode;

/// Include expansions for `zotero_get_items`.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GetItemsInclude {
    /// Add each item's Zotero data (`fields`): `true` for all, or the field names wanted.
    pub fields: FieldSelection,
    /// Add the child notes.
    pub notes: bool,
    /// Add every child attachment record (PDFs are always summarized in `pdfs`).
    pub attachments: bool,
    /// Zotero full text: `none` (default), `excerpt` or `full`.
    pub fulltext: FulltextMode,
}

/// Parameters for `zotero_get_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct GetItemsParams {
    /// Zotero item keys (e.g. `ABCD2345`): pass all the items you need in one call.
    pub item_keys: Vec<String>,
    #[serde(default)]
    pub include: GetItemsInclude,
}

// --- List collections params ---

/// Parameters for `zotero_list_collections`.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ListCollectionsParams {
    /// Return only this collection (by key) and its subcollections; default: the whole tree.
    pub parent: Option<String>,
    /// Also list collections in the trash.
    pub include_trashed: bool,
}

// --- List tags params ---

/// Filters for tag listing.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TagFilters {
    /// Only tags whose name starts with this prefix.
    pub prefix: Option<String>,
    /// Only tags used in this collection (collection key); not with `prefix`.
    pub collection_key: Option<String>,
}

/// Parameters for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListTagsParams {
    pub filters: Option<TagFilters>,
    /// Position of the first tag to return (default 0); continue with `page.next_offset`.
    #[serde(default)]
    pub offset: u64,
    /// Tags per page, 1-100 (default 50).
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
}

// --- Semantic search params ---

pub(crate) const SEMANTIC_LIMIT_DEFAULT: u64 = 10;
pub(crate) const SEMANTIC_LIMIT_MAX: u64 = 50;

const fn semantic_limit_default() -> u64 {
    SEMANTIC_LIMIT_DEFAULT
}

/// Parameters for `zotero_semantic_search`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SemanticSearchParams {
    /// What to find. For `dense` and `hybrid` it is embedded, so a sentence or question works best;
    /// for `keyword` it is matched word by word, so use the exact terms or symbols. Must not be empty.
    pub query: String,
    /// Maximum number of hits to return, 1-50 (default 10). A passage costs a few hundred tokens:
    /// start with 3-5 and read a hit's `section` for more context instead of searching again.
    #[serde(default = "semantic_limit_default")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: u64,
    /// Restricts the search: Qdrant's filter structure (`must`, `should`, `must_not`, `min_should`,
    /// nested filters) over the fields `item_key`, `attachment_key`, `item_type`, `tags`,
    /// `collections`, `creators`, `year`, `date_added`, `title`, `publication`, `section` and
    /// `page`. `laboro://docs/semantic/filtering` lists the conditions each field accepts.
    #[serde(default)]
    #[schemars(with = "Option<crate::semantic::filter::FilterSchema>")]
    pub filter: Option<serde_json::Value>,
    /// Also return passages from reference lists and bibliographies (default false: they are
    /// excluded because they rarely answer a conceptual question).
    #[serde(default)]
    pub include_bibliography: bool,
    /// The retrieval profile to run, by name; defaults to the server's default profile. The
    /// server instructions list the profiles and `laboro://docs/semantic/retrieval-profiles`
    /// describes each (passages or papers, vectors, rerank, cost).
    #[serde(default)]
    pub profile: Option<String>,
    /// `concise` (default) leaves out each hit's `references` and its page URIs in `resources`
    /// (`laboro://attachments/{attachment_key}/pages/{page}` reads a page); `full` returns them.
    #[serde(default)]
    pub detail: HitDetail,
}

/// How much of each hit `zotero_semantic_search` returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HitDetail {
    #[default]
    Concise,
    Full,
}

impl SemanticSearchParams {
    /// The trimmed query, or why the parameters are invalid.
    pub(crate) fn validated_query(&self) -> Result<&str, String> {
        let query = self.query.trim();
        if query.is_empty() {
            return Err("query must not be empty".to_owned());
        }
        if !(1..=SEMANTIC_LIMIT_MAX).contains(&self.limit) {
            return Err(format!("limit must be between 1 and {SEMANTIC_LIMIT_MAX}"));
        }
        Ok(query)
    }
}

// --- Read document params ---

/// What `zotero_read_document` returns of an attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DocumentPart {
    /// The heading tree with the size of every section, the document and Zotero's full text; no body text.
    Outline,
    /// One section (`section`): its own text and the summaries of its subsections.
    Section,
    /// The pages `pages.start` to `pages.end` of the extracted Markdown, whole pages while they fit.
    Pages,
    /// Every figure, chart and table: page, caption and image URI; no body text.
    Figures,
    /// The whole extracted Markdown.
    Document,
    /// Zotero's own full text of the PDF.
    Fulltext,
}

/// A 1-based, inclusive page range.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageRange {
    #[schemars(range(min = 1))]
    pub start: u32,
    /// Defaults to `start`.
    #[schemars(range(min = 1))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
}

/// Parameters for `zotero_read_document`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadDocumentParams {
    /// An attachment key, or a regular item's key to read its first PDF attachment; with `part`.
    #[serde(default)]
    pub attachment_key: Option<String>,
    /// What to read of the attachment; with `attachment_key`.
    #[serde(default)]
    pub part: Option<DocumentPart>,
    /// `part = section`: the position in the outline's heading tree (`2.3` is the third subsection of
    /// the second section; `0` is the text before the first heading), not the printed number.
    pub section: Option<String>,
    /// `part = pages`: the pages to read.
    pub pages: Option<PageRange>,
    /// The character to start at: the `next_offset` of a cut response. Defaults to 0.
    #[serde(default)]
    pub offset: usize,
    /// Instead of `attachment_key` and `part`: a `laboro://` URI as given by a hit, an outline, a
    /// returned image link or a tool description (documentation, facets, abstracts, images).
    /// A cut text ends with the URI to read on.
    #[serde(default)]
    pub uri: Option<String>,
}

// --- Write tool params ---
//
// The discriminated batch operation types and their shared sub-structs
// (`WriteOptions`, `Relation`, `PatchChanges`, `ItemOperation`,
// `CollectionOperation`, `AttachmentOperation`) are domain contracts owned by
// [`crate::zotero::contracts`]. They are re-exported here so the MCP tool input
// schemas and the Zotero service share one canonical set of types.

pub(crate) use crate::zotero::{AttachmentOperation, CollectionOperation, ItemOperation, WriteOptions};

/// Parameters for `zotero_write_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteItemsParams {
    pub operations: Vec<ItemOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write collections operations ---

/// Parameters for `zotero_write_collections`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteCollectionsParams {
    pub operations: Vec<CollectionOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write attachments operations ---

/// Parameters for `zotero_write_attachments`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteAttachmentsParams {
    pub operations: Vec<AttachmentOperation>,
    pub options: Option<WriteOptions>,
}

// --- Metadata translation params and results ---

/// Parameters for `zotero_lookup_identifier`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LookupIdentifierParams {
    /// 1-100 DOIs, ISBNs, PMIDs or arXiv IDs: bare (`10.2307/4486062`, `9780262033848`,
    /// `30044970`, `1706.03762`), prefixed (`doi:`, `ISBN`, `PMID:`, `arXiv:`) or as doi.org and
    /// arxiv.org URLs.
    pub identifiers: Vec<String>,
    /// Create the items that are not in the library yet. Default false: look up and report only.
    #[serde(default)]
    pub add: bool,
    /// With `add`, also create items whose identifier the library already holds. Default false.
    #[serde(default)]
    pub allow_duplicate: bool,
    /// Collection keys every created item joins.
    #[serde(default)]
    pub collections: Vec<String>,
    /// Tags every created item gets.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Ask the translation server again instead of using its cached answers. Default false.
    #[serde(default)]
    pub refresh: bool,
}

/// One item to enrich: a library item `key`, an `identifier` the library holds, or both.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichItemTarget {
    /// The library item key.
    pub key: Option<String>,
    /// A DOI, ISBN, PMID or arXiv ID. Alone, it selects the library item that carries it; with
    /// `key`, it replaces the identifier read from the item.
    pub identifier: Option<String>,
}

/// Parameters for `zotero_enrich_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichItemsParams {
    /// 1-100 items.
    pub items: Vec<EnrichItemTarget>,
    /// Write the filled fields. Default false: report what would be filled.
    #[serde(default)]
    pub apply: bool,
    /// Ask the translation server again instead of using its cached answers. Default false.
    #[serde(default)]
    pub refresh: bool,
}

/// Result for `zotero_lookup_identifier`: one result per distinct identifier.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct LookupIdentifierResult {
    #[serde(flatten)]
    pub envelope: WriteEnvelope,
    pub results: Vec<crate::zotero::translation::operation::LookupResult>,
}

/// Result for `zotero_enrich_items`: one result per item.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct EnrichItemsResult {
    #[serde(flatten)]
    pub envelope: WriteEnvelope,
    pub results: Vec<crate::zotero::translation::operation::EnrichResult>,
}
