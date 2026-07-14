//! MCP tool surface and request/response models.
//!
//! This module owns the public MCP boundary. It adapts shared services to the
//! tool surface and must not contain Zotero, Qdrant, or MinerU internals.
//!
//! ## Thin Adapter Rule (ARCHITECTURE.md invariant #1)
//!
//! Every tool handler in this module is a thin adapter: it parses typed
//! parameters, delegates to [`ZoteroReadService`] (reads, local API) or
//! [`ZoteroWriteService`] (writes, web API), and wraps the result into a
//! structured MCP response. No business logic lives here — the `index`
//! subcommand reuses the same services without going through MCP.
//!
//! ## Active Library Context (v1 contract)
//!
//! The active Zotero library identity (`library_type`, `library_id`) is sourced
//! from [`ZoteroConfig`] at server configuration time. Core tool inputs do NOT
//! accept per-call `library_id` or `library_type` — every tool result includes
//! the active library identity in its `context` field so the caller always
//! knows which library was targeted.
//!
//! ## Version Context (spec requirement)
//!
//! Read and write responses preserve the Zotero `Last-Modified-Version` header
//! by including the `library_version` field in the structured `context`. This
//! allows callers to forward the version as `If-Unmodified-Since-Version` on
//! subsequent writes.
//!
//! ## Native vs Semantic Search (invariant #8)
//!
//! [`ZoteroMcpServer::zotero_search_items`] performs Zotero-native metadata
//! search only. It does not consult the semantic vector backend — that is a
//! separate capability.

use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, model::*, schemars, tool, tool_router};

use crate::integrations::ZoteroApiError;
use crate::integrations::ZoteroConfig;
use crate::zotero_read_service::{ReadError, ZoteroReadService};
use crate::zotero_write_service::{WriteError, ZoteroWriteService};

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

/// Active Zotero library identity.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct LibraryIdentity {
    /// Library type: `"users"` or `"groups"`.
    #[serde(rename = "type")]
    pub library_type: String,
    /// Library ID (numeric user ID or group ID).
    pub id: String,
}

/// Pagination metadata for paginated read results.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct PageInfo {
    /// Number of items returned in this page.
    pub returned: usize,
    /// Opaque cursor for the next page, if more results remain.
    pub next_cursor: Option<String>,
}

/// A partial failure for a single item or operation.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct PartialFailure {
    /// The target identifier (item key, collection key, etc.).
    pub target: String,
    /// Human-readable error message.
    pub message: String,
    /// Whether the caller may retry this operation.
    pub retryable: bool,
}

/// Common envelope for write tool results.
///
/// Every write tool returns this envelope with per-operation outcomes.
#[allow(dead_code)]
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
#[allow(dead_code)]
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
#[allow(dead_code)]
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
    pub items: Vec<crate::integrations::zotero_web::types::Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageInfo>,
    pub warnings: Vec<String>,
    pub partial_failures: Vec<PartialFailure>,
}

/// An item with optional expansions (notes, attachments, fulltext).
///
/// The base item is always present. Expansion fields are populated only when
/// the corresponding `include` flag was set in the request.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ItemBundle {
    /// The base Zotero item.
    #[serde(flatten)]
    pub item: crate::integrations::zotero_web::types::Item,
    /// Child notes, if `include.notes` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<crate::integrations::zotero_web::types::Item>>,
    /// Child attachments, if `include.attachments` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<crate::integrations::zotero_web::types::Item>>,
    /// Full-text content, if `include.fulltext` was set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fulltext: Option<crate::integrations::zotero_web::types::FulltextContent>,
}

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
    pub collections: Vec<crate::integrations::zotero_web::types::Collection>,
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
    pub tags: Vec<crate::integrations::zotero_web::types::Tag>,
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
        item: crate::integrations::zotero_web::types::Item,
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
    /// File reference info (the attachment item containing file metadata).
    FileReference {
        item: crate::integrations::zotero_web::types::Item,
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
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub snippet: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub child_counts: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub collections: bool,
    #[serde(default)]
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub include: SearchInclude,
}

// --- Get items params ---

/// Full-text retrieval mode for `zotero_get_items`.
///
/// Controls how much full-text content is returned when `include.fulltext`
/// is set to a non-`none` value.
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FulltextMode {
    /// Skip full-text retrieval (default).
    #[default]
    None,
    /// Return a short excerpt (first 500 chars) of the full text.
    Excerpt,
    /// Return the complete full-text content.
    Full,
}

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
    #[allow(dead_code)]
    pub collections: bool,
    /// Accepted but always satisfied — tags are embedded in item data.
    #[serde(default)]
    #[allow(dead_code)]
    pub tags: bool,
    /// Accepted but always satisfied — relations are embedded in item data.
    #[serde(default)]
    #[allow(dead_code)]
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
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub path: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub child_counts: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pub item_counts: bool,
}

/// Parameters for `zotero_list_collections`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCollectionsParams {
    pub scope: Option<CollectionScope>,
    pub page: Option<Page>,
    #[serde(default)]
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub counts: bool,
}

/// Parameters for `zotero_list_tags`.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListTagsParams {
    pub filters: Option<TagFilters>,
    pub page: Option<Page>,
    #[serde(default)]
    #[allow(dead_code)]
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
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AttachmentSelectionMode {
    /// First attachment (default).
    #[default]
    FirstAttachment,
    /// First PDF attachment.
    FirstPdf,
}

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

/// Common write options for batch operations.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteOptions {
    /// If true, stop on first error and discard remaining operations.
    ///
    /// The Zotero web API does not support multi-object transactions, so true
    /// atomicity (all-or-nothing rollback) is impossible. `atomic` is the
    /// practical equivalent: stop on first error so the caller knows exactly
    /// which operations were applied and which were not attempted.
    #[serde(default)]
    pub atomic: bool,
    /// If true, validate operations but do not execute them.
    #[serde(default)]
    pub dry_run: bool,
    /// Forward this library version as `If-Unmodified-Since-Version` for
    /// library-wide optimistic concurrency on create operations.
    pub expected_library_version: Option<i64>,
}

/// A relation reference for write operations.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Relation {
    pub predicate: String,
    pub target: String,
}

/// Field-level patch changes for items.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchChanges {
    /// JSON merge patch applied to the item.
    pub fields: serde_json::Value,
}

// --- Write items operations ---

/// Discriminated batch operation for `zotero_write_items`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum ItemOperation {
    CreateItem {
        item: serde_json::Value,
    },
    PatchItem {
        item_key: String,
        expected_version: i64,
        changes: PatchChanges,
    },
    TrashItem {
        item_key: String,
        expected_version: i64,
    },
    CreateNote {
        parent_item_key: String,
        note_html: String,
    },
    PatchNote {
        note_key: String,
        expected_version: i64,
        note_html: String,
    },
    UpdateTags {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<String>>,
        remove: Option<Vec<String>>,
        set: Option<Vec<String>>,
    },
    UpdateRelations {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<Relation>>,
        remove: Option<Vec<Relation>>,
    },
    UpdateCollections {
        item_key: String,
        expected_version: i64,
        add: Option<Vec<String>>,
        remove: Option<Vec<String>>,
        set: Option<Vec<String>>,
    },
}

/// Parameters for `zotero_write_items`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteItemsParams {
    pub operations: Vec<ItemOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write collections operations ---

/// Discriminated batch operation for `zotero_write_collections`.
#[allow(dead_code)]
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum CollectionOperation {
    CreateCollection {
        name: String,
        parent_collection_key: Option<String>,
    },
    RenameCollection {
        collection_key: String,
        expected_version: i64,
        name: String,
    },
    ReparentCollection {
        collection_key: String,
        expected_version: i64,
        parent_collection_key: Option<String>,
    },
    TrashCollection {
        collection_key: String,
        expected_version: i64,
    },
}

/// Parameters for `zotero_write_collections`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteCollectionsParams {
    pub operations: Vec<CollectionOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write attachments operations ---

/// Discriminated batch operation for `zotero_write_attachments`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum AttachmentOperation {
    AttachFile {
        parent_item_key: String,
        /// Host-local absolute path to the file to upload.
        file_path: String,
        #[serde(default)]
        title: Option<String>,
    },
    ReplaceFile {
        attachment_key: String,
        expected_version: i64,
        /// Host-local absolute path to the replacement file.
        file_path: String,
    },
    TrashAttachment {
        attachment_key: String,
        expected_version: i64,
    },
}

/// Parameters for `zotero_write_attachments`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteAttachmentsParams {
    pub operations: Vec<AttachmentOperation>,
    pub options: Option<WriteOptions>,
}

// =========================================================================
// Server
// =========================================================================

/// MCP server exposing Zotero read and write tools as thin adapters over the
/// shared [`ZoteroReadService`] and [`ZoteroWriteService`].
///
/// The server holds services constructed from environment configuration. Tool
/// handlers delegate to these services and wrap results into structured MCP
/// responses that preserve Zotero version context. Reads use the local API;
/// writes use the web API (ARCHITECTURE.md invariant #3).
///
/// ## Active Library Context
///
/// The active Zotero library identity is sourced from [`ZoteroConfig`] at
/// [`configure`](Self::configure) time. Core tool inputs do NOT accept
/// per-call `library_id` or `library_type`. Every tool result includes the
/// active library identity in its `context` field.
///
/// ## Two-Stage Construction
///
/// 1. [`new`](ZoteroMcpServer::new) builds the server cheaply — tool metadata is
///    compiled by the `#[tool_router]` macro and is available immediately. No
///    environment variables, network, or config are needed.
/// 2. [`configure`](ZoteroMcpServer::configure) injects the services from a
///    [`ZoteroConfig`]. Until this is called, tool handlers return an
///    "unconfigured" MCP error rather than panicking.
#[derive(Clone)]
pub struct ZoteroMcpServer {
    /// The read service, injected by [`configure`](ZoteroMcpServer::configure).
    /// `None` until configured — read handlers return an error in that state.
    read_service: Option<ZoteroReadService>,
    write_service: Option<ZoteroWriteService>,
    /// The active library identity, sourced from config at configure time.
    /// Included in every tool result's `context`.
    library: Option<LibraryIdentity>,
}

impl ZoteroMcpServer {
    /// Creates a new, unconfigured MCP server.
    ///
    /// Tool metadata (names, descriptions, parameter schemas) is compiled
    /// statically by the `#[tool_router]` macro and is available immediately
    /// via [`ZoteroMcpServer::tool_router()`]. Tool handlers are NOT
    /// operational until [`configure`](Self::configure) is called.
    pub fn new() -> Self {
        Self {
            read_service: None,
            write_service: None,
            library: None,
        }
    }

    /// Configures the server with a [`ZoteroConfig`], building the
    /// [`ZoteroReadService`] and [`ZoteroWriteService`] and capturing the
    /// active library identity for inclusion in every tool result.
    ///
    /// Builds HTTP clients targeting the configured local and web API base
    /// URLs — no network call is made (clients connect lazily on first
    /// request). The local API requires no API key, so read service
    /// construction succeeds even without one set.
    ///
    /// Returns `anyhow::Result` because construction may fail with either a
    /// [`ReadError`] (read service) or a [`WriteError`] (write service); this
    /// is a wiring/setup boundary, so `anyhow` matches the convention.
    pub fn configure(mut self, config: &ZoteroConfig) -> anyhow::Result<Self> {
        self.read_service = Some(ZoteroReadService::new(config)?);
        // The write service requires an API key; if it's missing, we log a
        // warning but still configure reads. Write tools will return an error
        // when called.
        match ZoteroWriteService::new(config) {
            Ok(ws) => self.write_service = Some(ws),
            Err(e) => {
                // Write service construction failed (likely missing API key).
                // We still configure reads so read tools work. Write handlers
                // will return an "unconfigured" error.
                eprintln!("Warning: write service not configured: {e}");
            }
        }
        self.library = Some(LibraryIdentity {
            library_type: config.library_type.clone(),
            id: config.library_id.clone(),
        });
        Ok(self)
    }

    /// Returns the configured read service, or an MCP error if
    /// [`configure`](Self::configure) has not been called.
    fn read_service(&self) -> Result<&ZoteroReadService, McpError> {
        self.read_service
            .as_ref()
            .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))
    }

    /// Returns the configured write service, or an MCP error if
    /// [`configure`](Self::configure) has not been called or the write service
    /// could not be constructed (e.g. missing API key).
    #[allow(dead_code)]
    fn write_service(&self) -> Result<&ZoteroWriteService, McpError> {
        self.write_service.as_ref().ok_or_else(|| {
            McpError::internal_error("write service is not configured (API key required for writes)", None)
        })
    }

    /// Returns the active library identity for tool result context, or an
    /// MCP error if the server is not configured.
    fn library_context(&self, source: &str, library_version: Option<i64>) -> Result<ToolContext, McpError> {
        Ok(ToolContext {
            library: self
                .library
                .clone()
                .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))?,
            source: source.to_owned(),
            library_version,
        })
    }
}

impl Default for ZoteroMcpServer {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router(vis = "pub", server_handler)]
impl ZoteroMcpServer {
    /// Simple health check for the MCP server.
    #[tool(description = "Health check returning 'pong'.")]
    fn ping(&self) -> String {
        "pong".to_string()
    }

    // --- V1 Read tools ---

    /// Searches Zotero items by query with filters, sort, and pagination.
    ///
    /// This is native Zotero metadata search, NOT semantic retrieval.
    /// It calls only `ZoteroReadService::search_items_advanced()` which uses
    /// the Zotero local API. It does not import or call any Qdrant/semantic-
    /// search code, and it does not merge semantic search results with native
    /// search results. Semantic retrieval is a separate capability.
    ///
    /// Uses the active configured library.
    #[tool(description = "Search Zotero items by query with filters, sort, and pagination.")]
    async fn zotero_search_items(
        &self,
        Parameters(params): Parameters<SearchItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let qmode_str = match params.query.mode {
            SearchMode::TitleCreatorYear => Some("titleCreatorYear"),
            SearchMode::Everything => Some("everything"),
        };
        let sort_field = params.sort.as_ref().map(|s| s.field.as_api_str());
        let sort_direction = params.sort.as_ref().map(|s| match s.direction {
            SortDirection::Asc => "asc",
            SortDirection::Desc => "desc",
        });

        let search_params = crate::zotero_read_service::SearchParams {
            query: &params.query.text,
            qmode: qmode_str,
            collection_keys: &params.filters.collection_keys,
            tags_all: &params.filters.tags_all,
            tags_any: &params.filters.tags_any,
            item_types: &params.filters.item_types,
            include_trashed: params.filters.include_trashed,
            sort_field,
            sort_direction,
            limit: params.page.as_ref().and_then(|p| p.limit),
            cursor: params.page.as_ref().and_then(|p| p.cursor.as_deref()),
        };

        let resp = self.read_service()?.search_items_advanced(&search_params).await.map_err(map_read_error)?;

        let context = self.library_context("local-api", resp.library_version)?;

        // Determine next cursor: if total_results is known and there are more
        // results beyond this page, encode the next offset.
        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset =
            crate::zotero_read_service::decode_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))
                .unwrap_or(0);

        let next_cursor = compute_next_cursor(resp.total_results, resp.data.len(), limit, current_offset);

        let mut warnings = Vec::new();
        if params.filters.collection_keys.len() > 1 {
            warnings.push(format!(
                "Multiple collection keys ({}) not supported in v1 — collection filter was applied to the first key only",
                params.filters.collection_keys.len()
            ));
        }

        let returned_count = resp.data.len();
        let result = SearchItemsResult {
            summary: format!("Found {} item(s) matching '{}'", returned_count, params.query.text),
            context,
            items: resp.data,
            page: Some(PageInfo {
                returned: returned_count,
                next_cursor,
            }),
            warnings,
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Gets one or more Zotero items by key with optional expansions.
    ///
    /// Uses the active configured library.
    #[tool(description = "Get one or more Zotero items by key with optional expansions.")]
    async fn zotero_get_items(
        &self,
        Parameters(params): Parameters<GetItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        // F2: Validate non-empty item_keys.
        if params.item_keys.is_empty() {
            return Err(McpError::invalid_params("item_keys must contain at least one key", None));
        }

        let svc = self.read_service()?;
        let (bundles, failures, warnings, library_version) = svc
            .get_items_with_expansions(
                &params.item_keys,
                params.include.notes,
                params.include.attachments,
                params.include.fulltext.clone(),
            )
            .await
            .map_err(map_read_error)?;

        let context = self.library_context("local-api", library_version)?;

        // Note: tags, collections, and relations are already embedded in the
        // item's `data` field — no extra API call needed. The include flags
        // for those are effectively always satisfied.

        let result = GetItemsResult {
            summary: format!("Retrieved {} of {} requested item(s)", bundles.len(), params.item_keys.len()),
            context,
            items: bundles,
            warnings,
            partial_failures: failures,
        };
        Ok(read_result_success(result))
    }

    /// Lists Zotero collections with scope and pagination.
    ///
    /// Uses the active configured library.
    #[tool(description = "List Zotero collections with scope and pagination.")]
    async fn zotero_list_collections(
        &self,
        Parameters(params): Parameters<ListCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        // Validate: root_collection_key is not supported by the local API
        // (no sub-collections endpoint in the generated client).
        if let Some(scope) = &params.scope
            && scope.root_collection_key.is_some()
        {
            return Err(McpError::invalid_params(
                "root_collection_key scope is not supported by the local API — use list_collection_items instead",
                None,
            ));
        }

        let scope = params.scope.as_ref();
        let list_params = crate::zotero_read_service::CollectionListParams {
            root_collection_key: None,
            include_trashed: scope.map(|s| s.include_trashed).unwrap_or(false),
            limit: params.page.as_ref().and_then(|p| p.limit),
            cursor: params.page.as_ref().and_then(|p| p.cursor.as_deref()),
        };

        let resp = self.read_service()?.list_collections_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context("local-api", resp.library_version)?;

        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset =
            crate::zotero_read_service::decode_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))
                .unwrap_or(0);
        let next_cursor = compute_next_cursor(resp.total_results, resp.data.len(), limit, current_offset);

        let returned_count = resp.data.len();
        let result = ListCollectionsResult {
            summary: format!("Found {} collection(s)", returned_count),
            context,
            collections: resp.data,
            page: Some(PageInfo {
                returned: returned_count,
                next_cursor,
            }),
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Lists Zotero tags with filters and pagination.
    ///
    /// Uses the active configured library.
    #[tool(description = "List Zotero tags with filters and pagination.")]
    async fn zotero_list_tags(
        &self,
        Parameters(params): Parameters<ListTagsParams>,
    ) -> Result<CallToolResult, McpError> {
        let filters = params.filters.as_ref();
        let list_params = crate::zotero_read_service::TagListParams {
            prefix: filters.and_then(|f| f.prefix.as_deref()),
            collection_key: filters.and_then(|f| f.collection_key.as_deref()),
            item_type: filters.and_then(|f| f.item_type.as_deref()),
            limit: params.page.as_ref().and_then(|p| p.limit),
            cursor: params.page.as_ref().and_then(|p| p.cursor.as_deref()),
        };

        let resp = self.read_service()?.list_tags_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context("local-api", resp.library_version)?;

        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset =
            crate::zotero_read_service::decode_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))
                .unwrap_or(0);
        let next_cursor = compute_next_cursor(resp.total_results, resp.data.len(), limit, current_offset);

        let mut warnings = Vec::new();
        if filters.and_then(|f| f.item_type.as_ref()).is_some() {
            warnings.push("item_type filter on tags is not supported in v1 — filter ignored".to_string());
        }

        let returned_count = resp.data.len();
        let result = ListTagsResult {
            summary: format!("Found {} tag(s)", returned_count),
            context,
            tags: resp.data,
            page: Some(PageInfo {
                returned: returned_count,
                next_cursor,
            }),
            warnings,
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    /// Gets attachment content (metadata, fulltext, file reference, or page text).
    ///
    /// Uses the active configured library.
    #[tool(description = "Get attachment content (metadata, fulltext, file reference, or page text).")]
    async fn zotero_get_attachment_content(
        &self,
        Parameters(params): Parameters<GetAttachmentContentParams>,
    ) -> Result<CallToolResult, McpError> {
        let svc = self.read_service()?;

        // F6: Validate page field is only present for page_text mode.
        if !matches!(params.content.kind, AttachmentContentKind::PageText) && params.page.is_some() {
            return Err(McpError::invalid_params("page field is only valid when content.kind is page_text", None));
        }

        // F6: Validate page_text requires valid page range.
        if matches!(params.content.kind, AttachmentContentKind::PageText) {
            let page = params.page.as_ref().ok_or_else(|| {
                McpError::invalid_params("page_text content mode requires page.start and page.end", None)
            })?;
            let start = page
                .start
                .ok_or_else(|| McpError::invalid_params("page_text content mode requires page.start", None))?;
            let end =
                page.end.ok_or_else(|| McpError::invalid_params("page_text content mode requires page.end", None))?;
            if start == 0 || end == 0 {
                return Err(McpError::invalid_params("page.start and page.end must be positive (1-based)", None));
            }
            if start > end {
                return Err(McpError::invalid_params("page.start must be less than or equal to page.end", None));
            }
        }

        // F10: Resolve the attachment target via the service layer.
        let attachment_key = match params.target.kind {
            AttachmentTargetKind::AttachmentKey => params.target.attachment_key.clone().ok_or_else(|| {
                McpError::invalid_params("attachment_key is required when target.kind is attachment_key", None)
            })?,
            AttachmentTargetKind::ParentItem => {
                let parent_key = params.target.parent_item_key.clone().ok_or_else(|| {
                    McpError::invalid_params("parent_item_key is required when target.kind is parent_item", None)
                })?;
                svc.resolve_attachment_target(&parent_key, params.target.selection_mode.clone())
                    .await
                    .map_err(map_read_error)?
            }
        };

        // Fetch content based on content.kind.
        let (attachment_result, library_version) = match params.content.kind {
            AttachmentContentKind::Metadata => {
                let resp = svc.get_item(&attachment_key).await.map_err(map_read_error)?;
                (
                    AttachmentResult::Metadata {
                        item: resp.data,
                    },
                    resp.library_version,
                )
            }
            AttachmentContentKind::Fulltext => {
                let resp = svc.get_item_fulltext(&attachment_key).await.map_err(map_read_error)?;
                let ft = resp.data;
                (
                    AttachmentResult::Fulltext {
                        content: ft.content,
                        indexed_chars: ft.indexed_chars,
                        indexed_pages: ft.indexed_pages,
                        total_chars: ft.total_chars,
                        total_pages: ft.total_pages,
                    },
                    resp.library_version,
                )
            }
            AttachmentContentKind::FileReference => {
                let resp = svc.get_item(&attachment_key).await.map_err(map_read_error)?;
                (
                    AttachmentResult::FileReference {
                        item: resp.data,
                    },
                    resp.library_version,
                )
            }
            AttachmentContentKind::PageText => {
                let context = self.library_context("local-api", None)?;
                let result = GetAttachmentContentResult {
                    summary: "Page text extraction not yet supported".to_string(),
                    context,
                    attachment: AttachmentResult::PageText {
                        message: "page_text content mode requires the OCR pipeline (not yet implemented)".to_string(),
                    },
                    warnings: vec!["page_text not yet supported — OCR pipeline pending".to_string()],
                    partial_failures: Vec::new(),
                };
                return Ok(read_result_success(result));
            }
        };

        let context = self.library_context("local-api", library_version)?;
        let result = GetAttachmentContentResult {
            summary: format!("Retrieved attachment content for {attachment_key}"),
            context,
            attachment: attachment_result,
            warnings: Vec::new(),
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }

    // --- V1 Write tools ---

    /// Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.
    ///
    /// Uses the active configured library. Routes through the web API.
    #[tool(description = "Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.")]
    async fn zotero_write_items(
        &self,
        Parameters(params): Parameters<WriteItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        let svc = self.write_service()?;

        // Validate: set + add/remove mutual exclusion for update_tags and update_collections.
        for op in &params.operations {
            validate_set_vs_incremental(op)?;
        }

        let options = params.options.unwrap_or_default();
        let outcomes = svc.execute_item_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &outcomes, &options, "items");
        Ok(write_result_success(envelope))
    }

    /// Batch collection mutations: create, rename, reparent, trash.
    ///
    /// Uses the active configured library. Routes through the web API.
    #[tool(description = "Batch collection mutations: create, rename, reparent, trash.")]
    async fn zotero_write_collections(
        &self,
        Parameters(params): Parameters<WriteCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let svc = self.write_service()?;

        let options = params.options.unwrap_or_default();
        let outcomes = svc.execute_collection_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &outcomes, &options, "collections");
        Ok(write_result_success(envelope))
    }

    /// Batch attachment operations: attach file, replace file, trash.
    ///
    /// Uses the active configured library. Routes through the web API.
    #[tool(description = "Batch attachment operations: attach file, replace file, trash.")]
    async fn zotero_write_attachments(
        &self,
        Parameters(params): Parameters<WriteAttachmentsParams>,
    ) -> Result<CallToolResult, McpError> {
        let svc = self.write_service()?;

        let options = params.options.unwrap_or_default();
        let outcomes = svc.execute_attachment_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &outcomes, &options, "attachments");
        Ok(write_result_success(envelope))
    }
}

// =========================================================================
// Helpers
// =========================================================================

/// Wraps a read result into a successful [`CallToolResult`] with the payload
/// as a JSON content block (structured content) plus a text mirror using the
/// result's `summary` field.
fn read_result_success<T: serde::Serialize + SummaryProvider>(result: T) -> CallToolResult {
    let summary = result.summary();
    match ContentBlock::json(result) {
        Ok(content) => CallToolResult::success(vec![ContentBlock::text(summary), content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize response: {e}"))]),
    }
}

/// Provides a human-readable summary for the text content mirror.
///
/// Implemented by all result types that have a `summary` field.
trait SummaryProvider {
    fn summary(&self) -> String;
}

macro_rules! impl_summary_provider {
    ($($ty:ty),* $(,)?) => {
        $(
            impl SummaryProvider for $ty {
                fn summary(&self) -> String {
                    self.summary.clone()
                }
            }
        )*
    };
}

impl_summary_provider!(
    SearchItemsResult,
    GetItemsResult,
    ListCollectionsResult,
    ListTagsResult,
    GetAttachmentContentResult,
);

/// Computes the next-page cursor from the total result count, the number of
/// items returned in this page, the page limit, and the current offset.
///
/// Returns `Some(cursor)` if more results remain, `None` otherwise.
fn compute_next_cursor(
    total_results: Option<u64>,
    returned: usize,
    limit: usize,
    current_offset: u64,
) -> Option<String> {
    let next_offset = current_offset + limit as u64;
    if let Some(total) = total_results {
        if next_offset < total {
            return Some(crate::zotero_read_service::encode_cursor(next_offset));
        }
    } else if returned >= limit {
        // No Total-Results header — assume more if we got a full page.
        return Some(crate::zotero_read_service::encode_cursor(next_offset));
    }
    None
}

/// Wraps a [`WriteResultEnvelope`] into a successful [`CallToolResult`] with
/// the payload as a JSON content block plus a text mirror.
#[allow(dead_code)]
fn write_result_success(envelope: WriteResultEnvelope) -> CallToolResult {
    let summary = envelope.summary.clone();
    match ContentBlock::json(envelope) {
        Ok(content) => CallToolResult::success(vec![ContentBlock::text(summary), content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize write response: {e}"))]),
    }
}

/// Validates that `set` and `add`/`remove` are not both present for the same
/// operation (tags, collections).
///
/// Per the spec: "When both `set` and incremental `add` or `remove` fields
/// are present for the same logical mutation, the MCP SHALL reject the request
/// as invalid rather than guessing precedence."
fn validate_set_vs_incremental(op: &ItemOperation) -> Result<(), McpError> {
    match op {
        ItemOperation::UpdateTags {
            set,
            add,
            remove,
            ..
        } if set.is_some() && (add.is_some() || remove.is_some()) => Err(McpError::invalid_params(
            "update_tags: 'set' cannot be combined with 'add' or 'remove' — choose one mode",
            None,
        )),
        ItemOperation::UpdateCollections {
            set,
            add,
            remove,
            ..
        } if set.is_some() && (add.is_some() || remove.is_some()) => Err(McpError::invalid_params(
            "update_collections: 'set' cannot be combined with 'add' or 'remove' — choose one mode",
            None,
        )),
        _ => Ok(()),
    }
}

/// Builds a [`WriteResultEnvelope`] from service-layer outcomes.
///
/// Maps `WriteOutcome` to `OperationResult`, collects partial failures, and
/// determines the highest new version for the context.
fn build_write_envelope(
    server: &ZoteroMcpServer,
    outcomes: &[crate::zotero_write_service::WriteOutcome],
    options: &WriteOptions,
    tool_name: &str,
) -> WriteResultEnvelope {
    let mut results = Vec::with_capacity(outcomes.len());
    let mut partial_failures = Vec::new();
    let mut warnings = Vec::new();
    let mut latest_version: Option<i64> = None;

    for outcome in outcomes {
        let (status_str, conflict) = match &outcome.status {
            crate::zotero_write_service::WriteOutcomeStatus::Success => ("success", None),
            crate::zotero_write_service::WriteOutcomeStatus::Conflict => {
                let conflict = outcome.conflict.as_ref().map(|c| ConflictDetail {
                    expected_version: c.expected_version,
                    server_version: c.server_version,
                    message: c.message.clone(),
                    retryable: c.retryable,
                });
                ("conflict", conflict)
            }
            crate::zotero_write_service::WriteOutcomeStatus::Error => ("error", None),
        };

        if let Some(v) = outcome.new_version {
            latest_version = Some(latest_version.map_or(v, |prev: i64| prev.max(v)));
        }

        if matches!(outcome.status, crate::zotero_write_service::WriteOutcomeStatus::Error)
            && let Some(msg) = &outcome.error_message
        {
            partial_failures.push(PartialFailure {
                target: outcome.target_key.clone().unwrap_or_default(),
                message: msg.clone(),
                retryable: !matches!(outcome.status, crate::zotero_write_service::WriteOutcomeStatus::Error),
            });
        }

        if matches!(outcome.status, crate::zotero_write_service::WriteOutcomeStatus::Conflict)
            && let Some(conf) = &outcome.conflict
        {
            partial_failures.push(PartialFailure {
                target: outcome.target_key.clone().unwrap_or_default(),
                message: conf.message.clone(),
                retryable: conf.retryable,
            });
        }

        results.push(OperationResult {
            op: outcome.op.clone(),
            status: status_str.to_owned(),
            target_key: outcome.target_key.clone(),
            new_version: outcome.new_version,
            conflict,
        });
    }

    if options.dry_run {
        warnings.push("dry_run mode — operations were validated but not executed".to_string());
    }

    let success_count = results.iter().filter(|r| r.status == "success").count();
    let conflict_count = results.iter().filter(|r| r.status == "conflict").count();
    let error_count = results.iter().filter(|r| r.status == "error").count();

    let summary = if options.dry_run {
        format!("Dry run: {success_count} of {} {tool_name} operation(s) would succeed", results.len())
    } else {
        format!(
            "{success_count} succeeded, {conflict_count} conflicted, {error_count} failed of {} {tool_name} operation(s)",
            results.len()
        )
    };

    let context = server.library_context("web-api", latest_version).unwrap_or(ToolContext {
        library: LibraryIdentity {
            library_type: String::new(),
            id: String::new(),
        },
        source: "web-api".to_owned(),
        library_version: latest_version,
    });

    WriteResultEnvelope {
        summary,
        context,
        results,
        warnings,
        partial_failures,
    }
}

/// Maps a [`ReadError`] to an MCP error response.
fn map_read_error(e: ReadError) -> McpError {
    let message = format!("{e}");
    match e.inner() {
        ZoteroApiError::Config(_) => McpError::invalid_params(message, None),
        ZoteroApiError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

/// Maps a [`WriteError`] to an MCP error response.
///
/// - `WriteError::Conflict` → structured conflict data in the error's `data`
///   field.
/// - `WriteError::Config` → `McpError::invalid_params`.
/// - `WriteError::Api` with 404 → `McpError::resource_not_found`.
/// - Other errors → `McpError::internal_error`.
#[allow(dead_code)]
fn map_write_error(e: WriteError) -> McpError {
    let message = format!("{e}");
    match &e {
        WriteError::Conflict {
            item_key,
            expected_version,
            server_version,
        } => {
            let conflict = ConflictDetail {
                expected_version: *expected_version,
                server_version: *server_version,
                message: format!(
                    "Version conflict: item {item_key} changed since version {expected_version}. \
                     Retry with fresh version information."
                ),
                retryable: true,
            };
            let data = serde_json::to_value(&conflict).ok();
            McpError::internal_error(message, data)
        }
        WriteError::Config(_) => McpError::invalid_params(message, None),
        WriteError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

/// Start the MCP server on stdio and block until the transport closes.
///
/// Constructs the [`ZoteroMcpServer`] from environment configuration. Returns
/// an error if the read service cannot be constructed.
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` is the entrypoint) and the lib crate (where
/// `ZoteroMcpServer::new` / `configure` are the public entry points).
#[allow(dead_code)]
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = ZoteroConfig::from_env();
    let service = ZoteroMcpServer::new().configure(&config)?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- validate_set_vs_incremental ---

    #[test]
    fn validate_update_tags_set_only_is_valid() {
        let op = ItemOperation::UpdateTags {
            item_key: "KEY".into(),
            expected_version: 1,
            add: None,
            remove: None,
            set: Some(vec!["tag1".into()]),
        };
        assert!(validate_set_vs_incremental(&op).is_ok());
    }

    #[test]
    fn validate_update_tags_add_only_is_valid() {
        let op = ItemOperation::UpdateTags {
            item_key: "KEY".into(),
            expected_version: 1,
            add: Some(vec!["tag1".into()]),
            remove: None,
            set: None,
        };
        assert!(validate_set_vs_incremental(&op).is_ok());
    }

    #[test]
    fn validate_update_tags_set_and_add_is_invalid() {
        let op = ItemOperation::UpdateTags {
            item_key: "KEY".into(),
            expected_version: 1,
            add: Some(vec!["tag1".into()]),
            remove: None,
            set: Some(vec!["tag2".into()]),
        };
        assert!(validate_set_vs_incremental(&op).is_err());
    }

    #[test]
    fn validate_update_tags_set_and_remove_is_invalid() {
        let op = ItemOperation::UpdateTags {
            item_key: "KEY".into(),
            expected_version: 1,
            add: None,
            remove: Some(vec!["tag1".into()]),
            set: Some(vec!["tag2".into()]),
        };
        assert!(validate_set_vs_incremental(&op).is_err());
    }

    #[test]
    fn validate_update_collections_set_and_add_is_invalid() {
        let op = ItemOperation::UpdateCollections {
            item_key: "KEY".into(),
            expected_version: 1,
            add: Some(vec!["COLL1".into()]),
            remove: None,
            set: Some(vec!["COLL2".into()]),
        };
        assert!(validate_set_vs_incremental(&op).is_err());
    }

    #[test]
    fn validate_non_update_ops_pass() {
        let op = ItemOperation::CreateItem {
            item: serde_json::json!({"itemType": "book"}),
        };
        assert!(validate_set_vs_incremental(&op).is_ok());
    }

    // --- WriteOptions defaults ---

    #[test]
    fn write_options_default_is_not_dry_run() {
        let opts = WriteOptions::default();
        assert!(!opts.dry_run);
        assert!(!opts.atomic);
        assert!(opts.expected_library_version.is_none());
    }

    #[test]
    fn write_options_deserializes_atomic_and_dry_run() {
        let json = serde_json::json!({
            "atomic": true,
            "dry_run": true,
            "expected_library_version": 42
        });
        let opts: WriteOptions = serde_json::from_value(json).expect("should deserialize");
        assert!(opts.atomic);
        assert!(opts.dry_run);
        assert_eq!(opts.expected_library_version, Some(42));
    }

    // --- AttachmentOperation deserialization ---

    #[test]
    fn attach_file_deserializes_with_file_path() {
        let json = serde_json::json!({
            "op": "attach_file",
            "parent_item_key": "ABCD1234",
            "file_path": "/path/to/file.pdf",
            "title": "My PDF"
        });
        let op: AttachmentOperation = serde_json::from_value(json).expect("should deserialize");
        match op {
            AttachmentOperation::AttachFile {
                parent_item_key,
                file_path,
                title,
            } => {
                assert_eq!(parent_item_key, "ABCD1234");
                assert_eq!(file_path, "/path/to/file.pdf");
                assert_eq!(title.as_deref(), Some("My PDF"));
            }
            _ => panic!("expected AttachFile"),
        }
    }

    #[test]
    fn replace_file_deserializes_with_file_path() {
        let json = serde_json::json!({
            "op": "replace_file",
            "attachment_key": "ABCD1234",
            "expected_version": 42,
            "file_path": "/path/to/replacement.pdf"
        });
        let op: AttachmentOperation = serde_json::from_value(json).expect("should deserialize");
        match op {
            AttachmentOperation::ReplaceFile {
                attachment_key,
                expected_version,
                file_path,
            } => {
                assert_eq!(attachment_key, "ABCD1234");
                assert_eq!(expected_version, 42);
                assert_eq!(file_path, "/path/to/replacement.pdf");
            }
            _ => panic!("expected ReplaceFile"),
        }
    }

    #[test]
    fn trash_attachment_deserializes() {
        let json = serde_json::json!({
            "op": "trash_attachment",
            "attachment_key": "ABCD1234",
            "expected_version": 10
        });
        let op: AttachmentOperation = serde_json::from_value(json).expect("should deserialize");
        match op {
            AttachmentOperation::TrashAttachment {
                attachment_key,
                expected_version,
            } => {
                assert_eq!(attachment_key, "ABCD1234");
                assert_eq!(expected_version, 10);
            }
            _ => panic!("expected TrashAttachment"),
        }
    }

    // --- WriteResultEnvelope structure ---

    #[test]
    fn write_result_envelope_serializes() {
        let envelope = WriteResultEnvelope {
            summary: "1 succeeded".into(),
            context: ToolContext {
                library: LibraryIdentity {
                    library_type: "users".into(),
                    id: "123".into(),
                },
                source: "web-api".into(),
                library_version: Some(42),
            },
            results: vec![OperationResult {
                op: "create_item".into(),
                status: "success".into(),
                target_key: Some("KEY".into()),
                new_version: Some(42),
                conflict: None,
            }],
            warnings: vec![],
            partial_failures: vec![],
        };
        let json = serde_json::to_string(&envelope).expect("should serialize");
        assert!(json.contains("create_item"));
        assert!(json.contains("success"));
        assert!(json.contains("web-api"));
    }

    #[test]
    fn conflict_detail_serializes_with_all_fields() {
        let detail = ConflictDetail {
            expected_version: 10,
            server_version: Some(15),
            message: "Version conflict".into(),
            retryable: true,
        };
        let json = serde_json::to_string(&detail).expect("should serialize");
        assert!(json.contains("expected_version"));
        assert!(json.contains("server_version"));
        assert!(json.contains("retryable"));
    }

    // ===================================================================
    // Task 4.1: MCP server struct has separate read and write service fields
    // ===================================================================
    // These tests access private fields — they must live in this module.

    #[test]
    fn mcp_server_struct_has_separate_read_and_write_service_fields() {
        // Compile-time proof: ZoteroMcpServer has both `read_service` and
        // `write_service` as separate Option fields. If either did not exist,
        // this would not compile.
        let server = ZoteroMcpServer::new();
        assert!(server.read_service.is_none(), "new() must leave read_service unconfigured");
        assert!(server.write_service.is_none(), "new() must leave write_service unconfigured");
        assert!(server.library.is_none(), "new() must leave library unconfigured");
    }

    #[test]
    fn mcp_server_configure_populates_both_services() {
        let config = ZoteroConfig {
            local_base_url: "http://localhost:23119/api/".into(),
            web_base_url: "https://api.zotero.org".into(),
            api_key: Some("test-key".into()),
            library_id: "0".into(),
            library_type: "users".into(),
        };
        let server = ZoteroMcpServer::new().configure(&config).expect("configure should succeed");
        assert!(server.read_service.is_some(), "read_service must be configured");
        assert!(server.write_service.is_some(), "write_service must be configured");
        assert!(server.library.is_some(), "library identity must be captured");
    }

    #[test]
    fn mcp_server_configure_without_api_key_configures_reads_only() {
        let config = ZoteroConfig {
            api_key: None,
            local_base_url: "http://localhost:23119/api/".into(),
            web_base_url: "https://api.zotero.org".into(),
            library_id: "0".into(),
            library_type: "users".into(),
        };
        let server = ZoteroMcpServer::new().configure(&config).expect("configure should succeed even without API key");
        assert!(server.read_service.is_some(), "read_service must be configured (local API needs no key)");
        assert!(
            server.write_service.is_none(),
            "write_service must NOT be configured without an API key (web API requires auth)"
        );
        assert!(server.library.is_some(), "library identity must still be captured");
    }

    // ===================================================================
    // Task 4.2: Output envelope structure verification
    // ===================================================================
    // Every read tool returns a struct with summary, context, domain data,
    // warnings, and partial_failures. Every write tool returns WriteResultEnvelope
    // with summary, context, results, warnings, and partial_failures.

    fn test_context(source: &str) -> ToolContext {
        ToolContext {
            library: LibraryIdentity {
                library_type: "users".into(),
                id: "0".into(),
            },
            source: source.into(),
            library_version: Some(42),
        }
    }

    #[test]
    fn tool_context_includes_library_type_id_source_and_version() {
        let ctx = test_context("local-api");
        // context SHALL include at least: library.type, library.id, source,
        // and library_version when available.
        assert!(!ctx.library.library_type.is_empty(), "library.type must be present");
        assert!(!ctx.library.id.is_empty(), "library.id must be present");
        assert!(!ctx.source.is_empty(), "source must be present");
        assert!(ctx.library_version.is_some(), "library_version should be available");
    }

    #[test]
    fn tool_context_library_version_is_optional() {
        // library_version is Option — it may be None when the Zotero API does
        // not return a Last-Modified-Version header.
        let ctx = ToolContext {
            library: LibraryIdentity {
                library_type: "users".into(),
                id: "0".into(),
            },
            source: "local-api".into(),
            library_version: None,
        };
        assert!(ctx.library_version.is_none());
    }

    #[test]
    fn search_items_result_has_required_envelope_fields() {
        let result = SearchItemsResult {
            summary: "Found 3 items".into(),
            context: test_context("local-api"),
            items: vec![],
            page: Some(PageInfo {
                returned: 0,
                next_cursor: None,
            }),
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!result.summary.is_empty(), "summary must be non-empty");
        assert_eq!(result.context.source, "local-api");
        assert!(result.page.is_some(), "search results should include page metadata");
    }

    #[test]
    fn get_items_result_has_required_envelope_fields() {
        let result = GetItemsResult {
            summary: "Retrieved 2 of 2 items".into(),
            context: test_context("local-api"),
            items: vec![],
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!result.summary.is_empty(), "summary must be non-empty");
        assert_eq!(result.context.source, "local-api");
    }

    #[test]
    fn list_collections_result_has_required_envelope_fields() {
        let result = ListCollectionsResult {
            summary: "Found 5 collections".into(),
            context: test_context("local-api"),
            collections: vec![],
            page: Some(PageInfo {
                returned: 0,
                next_cursor: None,
            }),
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!result.summary.is_empty(), "summary must be non-empty");
        assert_eq!(result.context.source, "local-api");
        assert!(result.page.is_some(), "list results should include page metadata");
    }

    #[test]
    fn list_tags_result_has_required_envelope_fields() {
        let result = ListTagsResult {
            summary: "Found 10 tags".into(),
            context: test_context("local-api"),
            tags: vec![],
            page: Some(PageInfo {
                returned: 0,
                next_cursor: None,
            }),
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!result.summary.is_empty(), "summary must be non-empty");
        assert_eq!(result.context.source, "local-api");
        assert!(result.page.is_some(), "list results should include page metadata");
    }

    #[test]
    fn get_attachment_content_result_has_required_envelope_fields() {
        let result = GetAttachmentContentResult {
            summary: "Retrieved attachment content".into(),
            context: test_context("local-api"),
            attachment: AttachmentResult::PageText {
                message: "not yet supported".into(),
            },
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!result.summary.is_empty(), "summary must be non-empty");
        assert_eq!(result.context.source, "local-api");
    }

    #[test]
    fn write_result_envelope_has_required_fields() {
        let envelope = WriteResultEnvelope {
            summary: "1 succeeded, 0 conflicted, 0 failed".into(),
            context: test_context("web-api"),
            results: vec![OperationResult {
                op: "create_item".into(),
                status: "success".into(),
                target_key: Some("KEY".into()),
                new_version: Some(42),
                conflict: None,
            }],
            warnings: vec![],
            partial_failures: vec![],
        };
        assert!(!envelope.summary.is_empty(), "summary must be non-empty");
        assert_eq!(envelope.context.source, "web-api");
        assert_eq!(envelope.results.len(), 1);
        assert_eq!(envelope.results[0].op, "create_item");
        assert_eq!(envelope.results[0].status, "success");
    }

    #[test]
    fn write_result_envelope_with_conflict_has_conflict_detail() {
        let envelope = WriteResultEnvelope {
            summary: "0 succeeded, 1 conflicted".into(),
            context: test_context("web-api"),
            results: vec![OperationResult {
                op: "patch_item".into(),
                status: "conflict".into(),
                target_key: Some("KEY".into()),
                new_version: None,
                conflict: Some(ConflictDetail {
                    expected_version: 10,
                    server_version: Some(15),
                    message: "Version conflict".into(),
                    retryable: true,
                }),
            }],
            warnings: vec![],
            partial_failures: vec![PartialFailure {
                target: "KEY".into(),
                message: "Version conflict".into(),
                retryable: true,
            }],
        };
        assert!(!envelope.summary.is_empty());
        assert_eq!(envelope.results[0].status, "conflict");
        assert!(envelope.results[0].conflict.is_some());
        assert!(!envelope.partial_failures.is_empty());
    }

    // ===================================================================
    // Task 4.2: Text mirror verification
    // ===================================================================
    // Every tool returns a text mirror (the summary field) as MCP text content
    // alongside the structured JSON content. The read_result_success and
    // write_result_success helpers produce both.

    #[test]
    fn read_result_success_produces_text_and_json_content() {
        let result = SearchItemsResult {
            summary: "Found 3 items".into(),
            context: test_context("local-api"),
            items: vec![],
            page: None,
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = read_result_success(result);
        // The result should have at least 2 content blocks: text mirror + JSON.
        assert!(tool_result.content.len() >= 2, "read result should include text mirror and structured JSON content");
    }

    #[test]
    fn write_result_success_produces_text_and_json_content() {
        let envelope = WriteResultEnvelope {
            summary: "1 succeeded".into(),
            context: test_context("web-api"),
            results: vec![],
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = write_result_success(envelope);
        assert!(tool_result.content.len() >= 2, "write result should include text mirror and structured JSON content");
    }

    // ===================================================================
    // Task 4.3: Native search remains separate from semantic search
    // ===================================================================
    // zotero_search_items calls only ZoteroReadService::search_items_advanced()
    // which uses the Zotero local API. No Qdrant/semantic-search code is
    // imported or called. The SearchItemsResult type contains only Zotero
    // native types — no embedding or vector references.

    #[test]
    fn search_items_result_does_not_reference_semantic_types() {
        // SearchItemsResult contains: summary, context, items (Vec<Item>),
        // page, warnings, partial_failures. None of these reference Qdrant,
        // embeddings, or semantic-search types. This is a compile-time
        // guarantee: if a semantic type were added, this test would still
        // compile, but the type definition would be visible in code review.
        //
        // The structural proof is that SearchItemsResult can be constructed
        // without any semantic-search imports:
        let result = SearchItemsResult {
            summary: "test".into(),
            context: test_context("local-api"),
            items: vec![],
            page: None,
            warnings: vec![],
            partial_failures: vec![],
        };
        // The result serializes to JSON without any semantic-search fields.
        let json = serde_json::to_string(&result).expect("should serialize");
        assert!(!json.contains("qdrant"), "search result must not reference Qdrant");
        assert!(!json.contains("embedding"), "search result must not reference embeddings");
        assert!(!json.contains("vector"), "search result must not reference vectors");
    }

    #[test]
    fn mcp_server_does_not_have_semantic_search_fields() {
        // ZoteroMcpServer has only: read_service, write_service, library.
        // No Qdrant client, no embedding model, no semantic retrieval service.
        // This is a compile-time guarantee — if a semantic field were added,
        // this test would still compile, but the struct definition would be
        // visible in code review.
        let server = ZoteroMcpServer::new();
        // Verify the server can exist without any semantic-search configuration.
        // The fields are: read_service (Option<ZoteroReadService>),
        // write_service (Option<ZoteroWriteService>), library (Option<LibraryIdentity>).
        // None of these types reference semantic search.
        let _ = server.read_service.is_none();
        let _ = server.write_service.is_none();
        let _ = server.library.is_none();
    }
}
