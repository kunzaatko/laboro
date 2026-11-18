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
// services. Only `ZoteroMcpServer` is the genuine public API boundary.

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

/// Common envelope for write tool results.
///
/// Every write tool returns this envelope with per-operation outcomes.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct WriteResultEnvelope {
    /// Short text summary suitable for MCP `content`.
    pub summary: String,
    /// Execution context (library, source, version).
    pub context: ToolContext,
    /// Per-operation outcomes.
    pub results: Vec<OperationResult>,
    /// Non-fatal warnings.
    pub warnings: Vec<String>,
    /// Partial failures for operations that did not succeed.
    pub partial_failures: Vec<PartialFailure>,
}

/// Per-operation outcome for write tools.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct OperationResult {
    /// The operation discriminator (e.g. `"create_item"`, `"patch_item"`).
    pub op: String,
    /// Status: `"success"`, `"conflict"`, or `"error"`.
    pub status: String,
    /// The primary target key for this operation, when one exists.
    pub target_key: Option<String>,
    /// The new version from `Last-Modified-Version`, on success.
    pub new_version: Option<i64>,
    /// Conflict details, when `status` is `"conflict"`.
    pub conflict: Option<ConflictDetail>,
}

/// Structured conflict detail for version-mismatch (HTTP 412) outcomes.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ConflictDetail {
    /// The version the caller supplied as the precondition.
    pub expected_version: i64,
    /// The server's current version, if available.
    pub server_version: Option<i64>,
    /// Human-readable retry guidance.
    pub message: String,
    /// Whether the caller may retry with fresh version information.
    pub retryable: bool,
}

// -------------------------------------------------------------------------
// Per-tool read result structs (spec: each tool has a specific primary field)
// -------------------------------------------------------------------------

/// Result for `zotero_search_items`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct SearchItemsResult {
    pub summary: String,
    pub context: ToolContext,
    pub items: Vec<crate::zotero::Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
}

/// An item with optional expansions (notes, attachments, fulltext).
///
/// Domain contract owned by [`crate::zotero::contracts`]; re-exported for the
/// MCP result envelopes.
pub(crate) use crate::zotero::ItemBundle;

/// Result for `zotero_get_items`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct GetItemsResult {
    pub summary: String,
    pub context: ToolContext,
    pub items: Vec<ItemBundle>,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
}

/// Result for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ListCollectionsResult {
    pub summary: String,
    pub context: ToolContext,
    pub collections: Vec<crate::zotero::Collection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
}

/// Result for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ListTagsResult {
    pub summary: String,
    pub context: ToolContext,
    pub tags: Vec<crate::zotero::Tag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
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
    pub summary: String,
    pub context: ToolContext,
    pub attachment: AttachmentResult,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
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

/// Sort direction.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
pub(crate) enum SortDirection {
    #[serde(rename = "asc")]
    Asc,
    #[serde(rename = "desc")]
    Desc,
}

/// Sort field for item search results.
///
/// Maps to the Zotero API `sort` parameter values.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SortField {
    DateAdded,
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
    DateAddedAsc,
    DateModifiedAsc,
    LibraryCatalog,
    CallNumber,
    AccessDate,
    #[serde(rename = "dateAdded")]
    DateAddedRaw,
    #[serde(rename = "dateModified")]
    DateModifiedRaw,
}

impl SortField {
    /// Returns the Zotero API sort parameter string.
    pub(crate) fn as_api_str(&self) -> &'static str {
        match self {
            Self::DateAdded | Self::DateAddedRaw => "dateAdded",
            Self::DateModified | Self::DateModifiedRaw => "dateModified",
            Self::Title => "title",
            Self::Creator => "creator",
            Self::ItemType => "itemType",
            Self::Date => "date",
            Self::Publisher => "publisher",
            Self::PublicationTitle => "publicationTitle",
            Self::JournalAbbreviation => "journalAbbreviation",
            Self::Language => "language",
            Self::Rights => "rights",
            Self::DateAddedAsc => "dateAdded",
            Self::DateModifiedAsc => "dateModified",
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
pub(crate) enum SearchMode {
    #[default]
    #[serde(rename = "title_creator_year")]
    TitleCreatorYear,
    #[serde(rename = "everything")]
    Everything,
}

/// Filters for item search.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchFilters {
    /// Restrict to items in these collections.
    #[serde(default)]
    pub collection_keys: Vec<String>,
    /// Items must have ALL of these tags.
    #[serde(default)]
    pub tags_all: Vec<String>,
    /// Items must have at least one of these tags.
    #[serde(default)]
    pub tags_any: Vec<String>,
    /// Restrict to these item types.
    #[serde(default)]
    pub item_types: Vec<String>,
    /// Only items with attachments. Not yet implemented in v1.
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub has_attachments: Option<bool>,
    /// Include trashed items.
    #[serde(default)]
    pub include_trashed: bool,
}

/// Include expansions for search results.
///
/// All fields are accepted but not yet implemented in v1 — they will be
/// used when snippet extraction and child-count aggregation are added.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchInclude {
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub snippet: bool,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub child_counts: bool,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub collections: bool,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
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
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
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
#[serde(deny_unknown_fields)]
pub(crate) struct GetItemsInclude {
    #[serde(default)]
    pub notes: bool,
    #[serde(default)]
    pub attachments: bool,
    /// Accepted but always satisfied — collections are embedded in item data.
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub collections: bool,
    /// Accepted but always satisfied — tags are embedded in item data.
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub tags: bool,
    /// Accepted but always satisfied — relations are embedded in item data.
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub relations: bool,
    /// Full-text retrieval mode: `none` (default), `excerpt`, or `full`.
    #[serde(default)]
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
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub mode: CollectionScopeMode,
    /// Include trashed collections.
    #[serde(default)]
    pub include_trashed: bool,
}

/// Include expansions for collection listing.
///
/// All fields are accepted but not yet implemented in v1.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CollectionInclude {
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub path: bool,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub child_counts: bool,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub item_counts: bool,
}

/// Parameters for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCollectionsParams {
    pub scope: Option<CollectionScope>,
    pub page: Option<Page>,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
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
#[serde(deny_unknown_fields)]
pub(crate) struct TagInclude {
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub counts: bool,
}

/// Parameters for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListTagsParams {
    pub filters: Option<TagFilters>,
    pub page: Option<Page>,
    #[serde(default)]
    #[expect(dead_code, reason = "accepted but not yet honoured by the read path (bd ZoteroMCP-irh)")]
    pub include: TagInclude,
}

// --- Get attachment content params ---

/// How to resolve the attachment target.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
pub(crate) enum AttachmentTargetKind {
    #[serde(rename = "attachment_key")]
    AttachmentKey,
    #[serde(rename = "parent_item")]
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
pub(crate) enum AttachmentContentKind {
    #[serde(rename = "metadata")]
    Metadata,
    #[serde(rename = "fulltext")]
    Fulltext,
    #[serde(rename = "file_reference")]
    FileReference,
    #[serde(rename = "page_text")]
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
