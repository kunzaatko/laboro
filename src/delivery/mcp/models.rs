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

/// Execution context included in every tool result.
///
/// Carries the active library identity, the backend source used, and the
/// most relevant Zotero version context. Satisfies the spec requirement:
/// "context SHALL include at least library.type, library.id, source, and
/// library_version when available."
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ToolContext {
    /// The active Zotero library identity.
    pub library: LibraryIdentity,
    /// The backend source: `"local-api"` (reads) or `"web-api"` (writes).
    pub source: String,
    /// The Zotero library version from `Last-Modified-Version`, when available.
    /// Forward this as `If-Unmodified-Since-Version` on subsequent writes.
    pub library_version: Option<i64>,
}

/// Active Zotero library identity for tool-result `context`.
///
/// Re-exported from the shared driver so the MCP result envelopes and the
/// driver's client/selection layer share one canonical type (serialized with
/// the `type`/`id` wire shape).
pub(crate) use crate::zotero::LibraryIdentity;

/// Pagination metadata for paginated read results.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct PageInfo {
    /// Number of items returned in this page.
    pub returned: usize,
    /// Opaque cursor for the next page, if more results remain.
    pub next_cursor: Option<String>,
}

/// A partial failure for a single item or operation.
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported for the
/// MCP result envelopes.
pub(crate) use crate::zotero::PartialFailure;

/// Fields common to every tool result, flattened into each result struct.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct Envelope {
    /// Short text summary suitable for MCP `content`.
    pub summary: String,
    /// Execution context (library, source, version).
    pub context: ToolContext,
    /// Non-fatal warnings.
    pub warnings: Vec<String>,
    /// Partial failures for items or operations that did not succeed.
    pub partial_failures: Vec<PartialFailure>,
}

impl Envelope {
    /// An envelope with no warnings and no partial failures.
    pub(crate) fn new(summary: impl Into<String>, context: ToolContext) -> Self {
        Self {
            summary: summary.into(),
            context,
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        }
    }
}

/// Result for the write tools: the common envelope plus per-operation outcomes.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct WriteResultEnvelope {
    #[serde(flatten)]
    pub envelope: Envelope,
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
    pub items: Vec<crate::zotero::Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
}

/// An item with optional expansions (notes, attachments, fulltext).
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported for the
/// MCP result envelopes.
pub(crate) use crate::zotero::ItemBundle;

/// Result for `zotero_get_items`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct GetItemsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub items: Vec<ItemBundle>,
}

/// Result for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ListCollectionsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub collections: Vec<crate::zotero::Collection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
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
    /// Matching chunks, best score first.
    pub hits: Vec<crate::semantic::search::SearchHit>,
}

/// Discriminated attachment content result.
///
/// The `kind` tag identifies which content mode was returned, matching the
/// `content.kind` discriminator from the request.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
#[serde(tag = "kind")]
pub(crate) enum AttachmentResult {
    /// Attachment metadata (the attachment item itself).
    Metadata {
        item: crate::zotero::Item,
    },
    /// Full-text content extracted from the attachment.
    Fulltext {
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        indexed_chars: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        indexed_pages: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total_chars: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        total_pages: Option<i64>,
    },
    /// The attachment has no indexed full-text content (e.g. a PDF that has not
    /// been OCR'd/indexed by Zotero yet).
    ///
    /// The Zotero API returns `404 Not Found` from `GET /items/{key}/fulltext`
    /// when no full-text content is found for the item — a normal, expected
    /// state rather than an error. This variant lets callers distinguish "no
    /// fulltext yet" from a genuine retrieval failure.
    NoFulltext {
        message: String,
    },
    /// The target did not resolve to an attachment item — either the supplied
    /// `attachment_key` names a non-attachment item (e.g. a journal article) or
    /// the parent item has no attachment children (or no PDF when
    /// `selection_mode` requires one).
    ///
    /// This is a normal, expected state rather than an error; callers can
    /// distinguish "no attachment available" from a genuine retrieval failure.
    NoAttachment {
        message: String,
    },
    /// File reference info (the attachment item containing file metadata).
    FileReference {
        item: crate::zotero::Item,
    },
    /// Page-scoped text extraction (not yet supported in v1).
    PageText {
        message: String,
    },
}

/// Result for `zotero_get_attachment_content`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct GetAttachmentContentResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub attachment: AttachmentResult,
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

/// Generic pagination request.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    /// Maximum number of results to return.
    pub limit: Option<usize>,
    /// Opaque cursor from a previous response's `page.next_cursor`.
    pub cursor: Option<String>,
}

impl Page {
    pub(crate) fn limit(&self) -> Option<usize> {
        self.limit
    }

    pub(crate) fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }
}

/// Sort direction.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SortDirection {
    Asc,
    Desc,
}

/// Sort field for item search results.
///
/// Maps to the Zotero API `sort` parameter values.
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
#[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
pub(crate) struct SearchFilters {
    /// Restrict to items in these collections.
    pub collection_keys: Vec<String>,
    /// Items must have ALL of these tags.
    pub tags_all: Vec<String>,
    /// Items must have at least one of these tags.
    pub tags_any: Vec<String>,
    /// Restrict to these item types.
    pub item_types: Vec<String>,
    /// Only items with attachments. Not yet implemented in v1.
    pub has_attachments: Option<bool>,
    /// Include trashed items.
    pub include_trashed: bool,
}

/// Include expansions for search results.
///
/// All fields are accepted but not yet implemented in v1 — they will be
/// used when snippet extraction and child-count aggregation are added.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
pub(crate) struct SearchInclude {
    pub snippet: bool,
    pub child_counts: bool,
    pub collections: bool,
    pub tags: bool,
}

/// Parameters for `zotero_search_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchItemsParams {
    pub query: SearchQuery,
    #[serde(default)]
    pub filters: SearchFilters,
    pub sort: Option<Sort>,
    pub page: Option<Page>,
    /// Accepted but not yet implemented in v1.
    #[serde(default)]
    #[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub include: SearchInclude,
}

// --- Get items params ---

/// Full-text retrieval mode for `zotero_get_items`.
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported so the
/// MCP tool input schema and the Zotero service share one type.
pub(crate) use crate::zotero::FulltextMode;

/// Include expansions for `zotero_get_items`.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
pub(crate) struct GetItemsInclude {
    pub notes: bool,
    pub attachments: bool,
    /// Accepted but always satisfied — collections are embedded in item data.
    pub collections: bool,
    /// Accepted but always satisfied — tags are embedded in item data.
    pub tags: bool,
    /// Accepted but always satisfied — relations are embedded in item data.
    pub relations: bool,
    /// Full-text retrieval mode: `none` (default), `excerpt`, or `full`.
    pub fulltext: FulltextMode,
}

/// Parameters for `zotero_get_items`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct GetItemsParams {
    /// One or more Zotero item keys (e.g. `ABCD2345`).
    pub item_keys: Vec<String>,
    #[serde(default)]
    pub include: GetItemsInclude,
}

// --- List collections params ---

/// Scope mode for listing collections.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CollectionScopeMode {
    /// All collections (default).
    #[default]
    All,
    /// Only top-level collections (no parent).
    TopLevel,
    /// Flat list under the root collection.
    Flat,
}

/// Scope for listing collections.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CollectionScope {
    /// Restrict to children of this collection key.
    pub root_collection_key: Option<String>,
    /// Scope mode. Accepted but not yet implemented in v1.
    #[serde(default)]
    #[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub mode: CollectionScopeMode,
    /// Include trashed collections.
    #[serde(default)]
    pub include_trashed: bool,
}

/// Include expansions for collection listing.
///
/// All fields are accepted but not yet implemented in v1.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
pub(crate) struct CollectionInclude {
    pub path: bool,
    pub child_counts: bool,
    pub item_counts: bool,
}

/// Parameters for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCollectionsParams {
    pub scope: Option<CollectionScope>,
    pub page: Option<Page>,
    #[serde(default)]
    #[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub include: CollectionInclude,
}

// --- List tags params ---

/// Filters for tag listing.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TagFilters {
    /// Filter by tag prefix.
    pub prefix: Option<String>,
    /// Filter to tags used in this collection.
    pub collection_key: Option<String>,
    /// Filter to tags used on this item type.
    pub item_type: Option<String>,
}

/// Include expansions for tag listing.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
pub(crate) struct TagInclude {
    pub counts: bool,
}

/// Parameters for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListTagsParams {
    pub filters: Option<TagFilters>,
    pub page: Option<Page>,
    #[serde(default)]
    #[allow(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub include: TagInclude,
}

// --- Semantic search params ---

pub(crate) const SEMANTIC_LIMIT_DEFAULT: u64 = 10;
pub(crate) const SEMANTIC_LIMIT_MAX: u64 = 50;

const fn semantic_limit_default() -> u64 {
    SEMANTIC_LIMIT_DEFAULT
}

/// Parameters for `zotero_semantic_search`. All filters are optional and combined with AND.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SemanticSearchParams {
    /// What to find. For `dense` and `hybrid` it is embedded, so a sentence or question works best;
    /// for `keyword` it is matched word by word, so use the exact terms or symbols. Must not be empty.
    pub query: String,
    /// Maximum number of passages to return, 1-50 (default 10).
    #[serde(default = "semantic_limit_default")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: u64,
    /// Only passages of these parent items (Zotero item keys).
    #[serde(default)]
    pub item_keys: Vec<String>,
    /// Only passages of items of these Zotero item types, e.g. `journalArticle` or `book`.
    #[serde(default)]
    pub item_types: Vec<String>,
    /// Only passages of items carrying at least one of these tags (exact tag names).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Only passages of items directly in this collection (Zotero collection key).
    pub collection_key: Option<String>,
    /// Only passages of items with a matching creator; full-text match on the creator names,
    /// e.g. `Lovelace`.
    pub creator: Option<String>,
    /// Only passages of items published in this year or later.
    pub year_from: Option<i64>,
    /// Only passages of items published in this year or earlier.
    pub year_to: Option<i64>,
    /// Also return passages from reference lists and bibliographies (default false: they are
    /// excluded because they rarely answer a conceptual question).
    #[serde(default)]
    pub include_bibliography: bool,
    /// How to retrieve: `dense` (meaning, by embedding similarity), `keyword` (BM25 over the exact
    /// words and symbols of the passage, no embedding) or `hybrid` (both, fused). Defaults to the
    /// server's `[search].mode`. Prefer `keyword` or `hybrid` when the query names a symbol, an
    /// identifier or an exact term; `score` means a different thing in each mode.
    #[serde(default)]
    pub mode: Option<crate::semantic::search::SearchMode>,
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

// --- Get attachment content params ---

/// How to resolve the attachment target.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttachmentTargetKind {
    AttachmentKey,
    ParentItem,
}

/// How to select an attachment when targeting via parent item.
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported so the
/// MCP tool input schema and the Zotero service share one type.
pub(crate) use crate::zotero::AttachmentSelectionMode;

/// The attachment to resolve.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttachmentTarget {
    pub kind: AttachmentTargetKind,
    /// The attachment key (required when `kind` is `attachment_key`).
    pub attachment_key: Option<String>,
    /// The parent item key (required when `kind` is `parent_item`).
    pub parent_item_key: Option<String>,
    /// Selection mode for parent-item targeting.
    #[serde(default)]
    pub selection_mode: AttachmentSelectionMode,
}

/// What content to return for the attachment.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttachmentContentKind {
    Metadata,
    Fulltext,
    FileReference,
    PageText,
}

/// Content selection for attachment retrieval.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttachmentContent {
    pub kind: AttachmentContentKind,
}

/// Page range for `page_text` content.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttachmentPage {
    pub start: Option<u32>,
    pub end: Option<u32>,
}

/// Parameters for `zotero_get_attachment_content`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct GetAttachmentContentParams {
    pub target: AttachmentTarget,
    pub content: AttachmentContent,
    pub page: Option<AttachmentPage>,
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
    pub envelope: Envelope,
    pub results: Vec<crate::zotero::translation::operation::LookupResult>,
}

/// Result for `zotero_enrich_items`: one result per item.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct EnrichItemsResult {
    #[serde(flatten)]
    pub envelope: Envelope,
    pub results: Vec<crate::zotero::translation::operation::EnrichResult>,
}
