//! MCP tool surface and request/response models.
//!
//! This module owns the public MCP boundary. It adapts shared services to the
//! tool surface and must not contain Zotero, Qdrant, or MinerU internals.
//!
//! ## Thin Adapter Rule (ARCHITECTURE.md invariant #1)
//!
//! Every tool handler in this module is a thin adapter: it parses typed
//! parameters, delegates to the shared [`ZoteroDriver`] selection boundary, and
//! wraps the result into a structured MCP response. Reads resolve through
//! `SelectedReadService` (local-first with authenticated remote fallback);
//! writes resolve through the authenticated remote write service. No business
//! logic lives here — the `index` subcommand reuses the same lower layers
//! without going through MCP.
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
use crate::zotero::ReadError;
use crate::zotero::WriteError;
use crate::zotero::client::ClientPolicies;
use crate::zotero::driver::TransportEnablement;
use crate::zotero::driver::ZoteroDriver;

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
pub(crate) use crate::zotero::driver::LibraryIdentity;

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

pub(crate) use crate::zotero::{AttachmentOperation, CollectionOperation, ItemOperation, Relation, WriteOptions};

/// Parameters for `zotero_write_items`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteItemsParams {
    pub operations: Vec<ItemOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write collections operations ---

/// Parameters for `zotero_write_collections`.
#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteCollectionsParams {
    pub operations: Vec<CollectionOperation>,
    pub options: Option<WriteOptions>,
}

// --- Write attachments operations ---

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
/// shared [`ZoteroDriver`] and its selected services.
///
/// The server holds one configured driver built from environment configuration.
/// Tool handlers delegate through that driver and wrap results into structured
/// MCP responses that preserve Zotero version context. Read handlers use the
/// actual selected backend (`local-api` when available, otherwise `web-api`);
/// write handlers always route through `web-api` (ARCHITECTURE.md invariant
/// #3).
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
/// 2. [`configure`](ZoteroMcpServer::configure) constructs a [`ZoteroDriver`]
///    (async — it verifies local/remote transports) and retains it. Until this
///    is called, tool handlers return an "unconfigured" MCP error rather than
///    panicking.
#[derive(Clone)]
pub struct ZoteroLibraryTools {
    /// The [`ZoteroDriver`] that owns the verified typed clients and read/write
    /// service selection, injected by [`configure`](ZoteroLibraryTools::configure).
    /// `None` until configured — tool handlers return an error in that state.
    driver: Option<ZoteroDriver>,
}

impl ZoteroLibraryTools {
    /// Creates a new, unconfigured MCP server.
    ///
    /// Tool metadata (names, descriptions, parameter schemas) is compiled
    /// statically by the `#[tool_router]` macro and is available immediately
    /// via [`ZoteroLibraryTools::tool_router()`]. Tool handlers are NOT
    /// operational until [`configure`](Self::configure) is called.
    pub fn new() -> Self {
        Self {
            driver: None,
        }
    }

    /// Configures the server with a [`ZoteroConfig`], building a [`ZoteroDriver`]
    /// and retaining it for all tool interactions.
    ///
    /// The driver validates the enabled local transport (health check) and
    /// authenticates the enabled remote transport (key + library check)
    /// asynchronously, retaining only verified typed clients. It owns the
    /// active library identity used in every tool result's `context`.
    ///
    /// Returns `anyhow::Result` because construction may fail at this wiring
    /// boundary (e.g. an unparseable library ID); a `None` driver state is left
    /// to the caller only via [`new`](Self::new) + error here.
    pub async fn configure(self, config: &ZoteroConfig) -> anyhow::Result<Self> {
        self.configure_with_enablement(config, TransportEnablement::all()).await
    }

    /// Configures the server with an explicit transport enablement policy.
    ///
    /// This provides a construction seam for independently enabling local and
    /// remote transports while preserving [`configure`](Self::configure) as the
    /// default-all behavior.
    pub async fn configure_with_enablement(
        self,
        config: &ZoteroConfig,
        enablement: TransportEnablement,
    ) -> anyhow::Result<Self> {
        let policies = ClientPolicies::default();
        self.configure_with_policies(config, enablement, &policies).await
    }

    /// Configures the server with explicit transport enablement and client
    /// execution policies.
    ///
    /// This exposes the policy-injection seam from the MCP router boundary so
    /// future app configuration can wire non-default transport policies without
    /// bypassing this adapter layer.
    pub async fn configure_with_policies(
        mut self,
        config: &ZoteroConfig,
        enablement: TransportEnablement,
        policies: &ClientPolicies,
    ) -> anyhow::Result<Self> {
        let driver = ZoteroDriver::new_with_policies(config, enablement, policies)
            .await
            .map_err(|e| anyhow::anyhow!("failed to configure Zotero driver: {e}"))?;
        self.driver = Some(driver);
        Ok(self)
    }

    /// Returns the configured [`ZoteroDriver`], or an MCP error if
    /// [`configure`](Self::configure) has not been called.
    fn driver(&self) -> Result<&ZoteroDriver, McpError> {
        self.driver
            .as_ref()
            .ok_or_else(|| McpError::internal_error("server is not configured — call configure() first", None))
    }

    /// Returns the selected read service (local-first, remote fallback), or an
    /// MCP error when no usable read backend exists.
    fn read_service(&self) -> Result<crate::zotero::driver::SelectedReadService<'_>, McpError> {
        self.driver()?.read_service().map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    /// Returns the remote write facade, or an MCP error when no authenticated
    /// remote backend is available.
    fn write_service(&self) -> Result<crate::zotero::driver::SelectedWriteService<'_>, McpError> {
        self.driver()?.write_service().map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    /// Returns the active library identity for tool result context, or an
    /// MCP error if the server is not configured.
    fn library_context(&self, source: &str, library_version: Option<i64>) -> Result<ToolContext, McpError> {
        Ok(ToolContext {
            library: self.driver()?.library_identity(),
            source: source.to_owned(),
            library_version,
        })
    }

    /// Builds a graceful, non-error [`GetAttachmentContentResult`] indicating
    /// that the request did not resolve to an attachment item.
    ///
    /// Used when the supplied `attachment_key` names a non-attachment item or a
    /// parent item has no attachment children. Lets callers treat "no attachment
    /// available" as a normal outcome rather than a hard MCP error.
    fn no_attachment_result(
        &self,
        source: &str,
        requested_key: &str,
        reason: &str,
    ) -> Result<CallToolResult, McpError> {
        let context = self.library_context(source, None)?;
        let result = GetAttachmentContentResult {
            summary: format!("No attachment available for {requested_key}"),
            context,
            attachment: AttachmentResult::NoAttachment {
                message: reason.to_owned(),
            },
            warnings: vec![reason.to_owned()],
            partial_failures: Vec::new(),
        };
        Ok(read_result_success(result))
    }
}

impl Default for ZoteroLibraryTools {
    fn default() -> Self {
        Self::new()
    }
}

pub type ZoteroMcpServer = ZoteroLibraryTools;

#[tool_router(vis = "pub", server_handler)]
impl ZoteroLibraryTools {
    /// Simple health check for the MCP server.
    #[tool(description = "Health check returning 'pong'.")]
    fn ping(&self) -> String {
        "pong".to_string()
    }

    // --- V1 Read tools ---

    /// Searches Zotero items by query with filters, sort, and pagination.
    ///
    /// This is native Zotero metadata search, NOT semantic retrieval.
    /// It delegates through the selected read backend (`local-api` preferred,
    /// `web-api` fallback). It does not import or call any Qdrant/semantic-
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

        let search_params = crate::zotero::SearchParams {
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

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.search_items_advanced(&search_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version)?;

        // Determine next cursor: if total_results is known and there are more
        // results beyond this page, encode the next offset.
        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset = decode_page_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))?;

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
        let source = svc.source_label();
        let (bundles, failures, warnings, library_version) = svc
            .get_items_with_expansions(
                &params.item_keys,
                params.include.notes,
                params.include.attachments,
                params.include.fulltext.clone(),
            )
            .await
            .map_err(map_read_error)?;

        let context = self.library_context(source, library_version)?;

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
        let list_params = crate::zotero::CollectionListParams {
            root_collection_key: None,
            include_trashed: scope.map(|s| s.include_trashed).unwrap_or(false),
            limit: params.page.as_ref().and_then(|p| p.limit),
            cursor: params.page.as_ref().and_then(|p| p.cursor.as_deref()),
        };

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.list_collections_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version)?;

        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset = decode_page_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))?;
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
        let list_params = crate::zotero::TagListParams {
            prefix: filters.and_then(|f| f.prefix.as_deref()),
            collection_key: filters.and_then(|f| f.collection_key.as_deref()),
            item_type: filters.and_then(|f| f.item_type.as_deref()),
            limit: params.page.as_ref().and_then(|p| p.limit),
            cursor: params.page.as_ref().and_then(|p| p.cursor.as_deref()),
        };

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.list_tags_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version)?;

        let limit = params.page.as_ref().and_then(|p| p.limit).unwrap_or(50);
        let current_offset = decode_page_cursor(params.page.as_ref().and_then(|p| p.cursor.as_deref()))?;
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
        let source = svc.source_label();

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
                match svc.resolve_attachment_target(&parent_key, params.target.selection_mode.clone()).await {
                    Ok(key) => key,
                    // A parent item with no attachment children (or no PDF when
                    // `selection_mode` requires one) is a normal state, not an
                    // error — report it gracefully.
                    Err(e) if is_no_attachment(&e) => {
                        let reason = format!("No attachment resolved for parent item {parent_key}: {}", e.inner());
                        return self.no_attachment_result(source, &parent_key, &reason);
                    }
                    Err(e) => return Err(map_read_error(e)),
                }
            }
        };

        // Fetch content based on content.kind.
        let (attachment_result, library_version) = match params.content.kind {
            AttachmentContentKind::Metadata => {
                let resp = svc.get_item(&attachment_key).await.map_err(map_read_error)?;
                if resp.data.data.item_type != "attachment" {
                    let reason = format!(
                        "Item {attachment_key} is of type '{}' and is not an attachment",
                        resp.data.data.item_type
                    );
                    return self.no_attachment_result(source, &attachment_key, &reason);
                }
                (
                    AttachmentResult::Metadata {
                        item: resp.data,
                    },
                    resp.library_version,
                )
            }

            AttachmentContentKind::Fulltext => {
                match svc.get_item_fulltext(&attachment_key).await {
                    Ok(resp) => {
                        let ft: &crate::zotero::generated::zotero_web::types::FulltextContent = &resp.data;
                        (
                            AttachmentResult::Fulltext {
                                content: ft.content.clone(),
                                indexed_chars: ft.indexed_chars,
                                indexed_pages: ft.indexed_pages,
                                total_chars: ft.total_chars,
                                total_pages: ft.total_pages,
                            },
                            resp.library_version,
                        )
                    }
                    // The Zotero API returns 404 from `GET /items/{key}/fulltext`
                    // when no full-text content is indexed for the item — a
                    // normal, documented state (e.g. a PDF not yet OCR'd), not
                    // an error. Report it as a structured result rather than a
                    // hard MCP error, consistent with how `zotero_get_items`
                    // `include.fulltext` downgrades the same condition to a
                    // warning.
                    Err(e) if is_no_fulltext(&e) => {
                        let context = self.library_context(source, None)?;
                        let result = GetAttachmentContentResult {
                            summary: format!("No full-text content is indexed for attachment {attachment_key}"),
                            context,
                            attachment: AttachmentResult::NoFulltext {
                                message: format!(
                                    "No full-text content was found for attachment {attachment_key} \
                                     (the Zotero API returned 404). The PDF may not have been OCR'd/indexed yet."
                                ),
                            },
                            warnings: vec![format!("No full-text content is indexed for attachment {attachment_key}")],
                            partial_failures: Vec::new(),
                        };
                        return Ok(read_result_success(result));
                    }
                    Err(e) => return Err(map_read_error(e)),
                }
            }

            AttachmentContentKind::FileReference => {
                let resp = svc.get_item(&attachment_key).await.map_err(map_read_error)?;
                if resp.data.data.item_type != "attachment" {
                    let reason = format!(
                        "Item {attachment_key} is of type '{}' and is not an attachment",
                        resp.data.data.item_type
                    );
                    return self.no_attachment_result(source, &attachment_key, &reason);
                }
                (
                    AttachmentResult::FileReference {
                        item: resp.data,
                    },
                    resp.library_version,
                )
            }
            AttachmentContentKind::PageText => {
                let context = self.library_context(source, None)?;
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

        let context = self.library_context(source, library_version)?;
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

        let envelope = build_write_envelope(self, &outcomes, &options, "items")?;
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

        let envelope = build_write_envelope(self, &outcomes, &options, "collections")?;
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

        let envelope = build_write_envelope(self, &outcomes, &options, "attachments")?;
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
            return Some(crate::zotero::encode_cursor(next_offset));
        }
    } else if returned >= limit {
        // No Total-Results header — assume more if we got a full page.
        return Some(crate::zotero::encode_cursor(next_offset));
    }
    None
}

/// Decodes an opaque page cursor into an offset.
///
/// Invalid cursors are reported as MCP invalid-params errors instead of
/// silently defaulting to page 0.
fn decode_page_cursor(cursor: Option<&str>) -> Result<u64, McpError> {
    crate::zotero::decode_cursor(cursor).map_err(|e| McpError::invalid_params(format!("invalid cursor: {e}"), None))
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
    server: &ZoteroLibraryTools,
    outcomes: &[crate::zotero::WriteOutcome],
    options: &WriteOptions,
    tool_name: &str,
) -> Result<WriteResultEnvelope, McpError> {
    let mut results = Vec::with_capacity(outcomes.len());
    let mut partial_failures = Vec::new();
    let mut warnings = Vec::new();
    let mut latest_version: Option<i64> = None;

    for outcome in outcomes {
        let (status_str, conflict) = match &outcome.status {
            crate::zotero::WriteOutcomeStatus::Success => ("success", None),
            crate::zotero::WriteOutcomeStatus::Conflict => {
                let conflict = outcome.conflict.as_ref().map(|c| ConflictDetail {
                    expected_version: c.expected_version,
                    server_version: c.server_version,
                    message: c.message.clone(),
                    retryable: c.retryable,
                });
                ("conflict", conflict)
            }
            crate::zotero::WriteOutcomeStatus::Error => ("error", None),
        };

        if let Some(v) = outcome.new_version {
            latest_version = Some(latest_version.map_or(v, |prev: i64| prev.max(v)));
        }

        if matches!(outcome.status, crate::zotero::WriteOutcomeStatus::Error)
            && let Some(msg) = &outcome.error_message
        {
            partial_failures.push(PartialFailure {
                target: outcome.target_key.clone().unwrap_or_default(),
                message: msg.clone(),
                retryable: !matches!(outcome.status, crate::zotero::WriteOutcomeStatus::Error),
            });
        }

        if matches!(outcome.status, crate::zotero::WriteOutcomeStatus::Conflict)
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

    let context = server.library_context("web-api", latest_version)?;

    Ok(WriteResultEnvelope {
        summary,
        context,
        results,
        warnings,
        partial_failures,
    })
}

/// Returns `true` when a read error is the documented Zotero "no full-text
/// content" response (`404 Not Found` from `GET /items/{key}/fulltext`).
///
/// This is a normal, expected state (a PDF that has not been OCR'd/indexed),
/// not a transport or configuration failure — callers route it to a graceful
/// result rather than a hard error.
fn is_no_fulltext(e: &ReadError) -> bool {
    matches!(
        e.inner(),
        ZoteroApiError::Api {
            status: 404,
            ..
        }
    )
}

/// Returns `true` when a read error indicates that no attachment resolved from
/// a parent item — i.e. the `Config` errors produced by
/// [`SelectedReadService::resolve_attachment_target`] when a parent has no
/// attachment children or no matching PDF.
///
/// This is a normal, expected state (e.g. a parent with no child attachments),
/// not a transport or configuration failure — callers route it to a graceful
/// result rather than a hard error.
///
/// The match is deliberately coupled to the exact messages emitted by
/// `resolve_attachment_target` in `src/zotero/service.rs`; keep them in sync.
fn is_no_attachment(e: &ReadError) -> bool {
    matches!(
        e.inner(),
        ZoteroApiError::Config(msg)
            if msg.starts_with("No attachments found for parent item")
                || msg.starts_with("No attachment found for parent item")
                || msg.starts_with("No PDF attachment found for parent item")
    )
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
/// an error if the driver cannot be constructed.
///
/// `#[allow(dead_code)]`: this module is compiled by both the binary crate
/// (where `serve` is the entrypoint) and the lib crate (where
/// `ZoteroMcpServer::new` / `configure` are the public entry points).
#[allow(dead_code)]
pub(crate) async fn serve() -> anyhow::Result<()> {
    let config = ZoteroConfig::from_env();
    let service = ZoteroMcpServer::new().configure(&config).await?;
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    /// Locks the versioned contract of each MCP tool the server exposes.
    ///
    /// The `#[tool_router]` macro compiles the static tool metadata (names,
    /// descriptions, parameter JSON schemas) at build time, so these tests need
    /// no server instance, env vars, or network — mirroring `examples/list_tools.rs`.
    ///
    /// Each tool has its own explicit [`#[test]`](std::test) with its own `insta`
    /// snapshot, so a contract change (a renamed/added/removed tool, an altered
    /// description, a shifted parameter schema) fails the specific tool's test and
    /// is deliberately reviewed via `cargo insta review`. Adding a new tool is a
    /// deliberate act: add a test here for it.
    ///
    /// See ARCHITECTURE.md §V1 MCP Tool Catalog for the intended tool set.
    #[cfg(test)]
    mod mcp_tool_surface_snapshot {
        use super::super::ZoteroMcpServer;

        /// Serialize one tool's full definition — exactly the object handed to an
        /// MCP client — and assert it matches the tool's own snapshot.
        ///
        /// Fails loudly (rather than silently) if the named tool is no longer
        /// exposed, which catches removals/renames even before the snapshot diff.
        fn assert_tool_snapshot(name: &str) {
            let tools = ZoteroMcpServer::tool_router().list_all();
            let tool = tools
                .iter()
                .find(|t| t.name.as_ref() == name)
                .unwrap_or_else(|| panic!("tool {name:?} is not exposed by the server"));
            let definition = serde_json::to_string_pretty(tool).expect("tool definition serializes");
            insta::assert_snapshot!(name, definition);
        }

        #[test]
        fn ping() {
            assert_tool_snapshot("ping");
        }

        #[test]
        fn zotero_search_items() {
            assert_tool_snapshot("zotero_search_items");
        }

        #[test]
        fn zotero_get_items() {
            assert_tool_snapshot("zotero_get_items");
        }

        #[test]
        fn zotero_list_collections() {
            assert_tool_snapshot("zotero_list_collections");
        }

        #[test]
        fn zotero_list_tags() {
            assert_tool_snapshot("zotero_list_tags");
        }

        #[test]
        fn zotero_get_attachment_content() {
            assert_tool_snapshot("zotero_get_attachment_content");
        }

        #[test]
        fn zotero_write_items() {
            assert_tool_snapshot("zotero_write_items");
        }

        #[test]
        fn zotero_write_collections() {
            assert_tool_snapshot("zotero_write_collections");
        }

        #[test]
        fn zotero_write_attachments() {
            assert_tool_snapshot("zotero_write_attachments");
        }
    }

    use super::*;
    use crate::integrations::LAST_MODIFIED_VERSION_HEADER;
    use crate::zotero::client::no_throttle_no_backoff_policies;
    use crate::zotero::driver::TransportEnablement;
    use crate::zotero::generated::zotero_web::types;

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    fn config_at_urls(local_url: &str, web_url: &str, api_key: Option<&str>) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: local_url.to_owned(),
            web_base_url: web_url.to_owned(),
            api_key: api_key.map(str::to_owned),
            library_id: "0".to_owned(),
            library_type: "users".to_owned(),
        }
    }

    fn mock_local_versions_ok(server: &httpmock::MockServer) {
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
        });
    }

    fn mock_remote_auth_ok(server: &httpmock::MockServer, api_key: &str) {
        server.get_current_key(|when, then| {
            when.zotero_api_key(api_key).zotero_api_version(3);
            then.ok(&types::KeyInfo {
                access: None,
                key: Some(api_key.to_owned()),
                user_id: 0,
                username: "test-user".to_owned(),
            });
        });
    }

    fn mock_remote_versions_ok(server: &httpmock::MockServer, api_key: &str) {
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
        });
    }

    fn item_data(item_type: &str, title: &str) -> types::ItemData {
        types::ItemData {
            collections: Vec::new(),
            creators: Vec::new(),
            date_added: None,
            date_modified: None,
            item_type: item_type.into(),
            key: None,
            parent_item: None,
            relations: None,
            tags: Vec::new(),
            title: Some(title.into()),
            version: None,
            note: None,
            link_mode: None,
            content_type: None,
            filename: None,
            md5: None,
            mtime: None,
        }
    }

    fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
        types::Item {
            data: item_data(item_type, title),
            key: key.into(),
            library: None,
            links: None,
            meta: None,
            version,
        }
    }

    fn structured_json(result: &CallToolResult) -> serde_json::Value {
        match &result.content[1] {
            ContentBlock::Text(tc) => serde_json::from_str(&tc.text).expect("structured content must be valid JSON"),
            other => panic!("expected JSON text content block, got {other:?}"),
        }
    }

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

    fn test_config() -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: "http://localhost:23119/api/".into(),
            web_base_url: "https://api.zotero.org".into(),
            api_key: Some("test-key".into()),
            library_id: "0".into(),
            library_type: "users".into(),
        }
    }

    #[test]
    fn mcp_server_new_leaves_driver_unconfigured() {
        let server = ZoteroMcpServer::new();
        assert!(server.driver.is_none(), "new() must leave driver unconfigured");
    }

    #[tokio::test]
    async fn mcp_server_configure_populates_driver() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        assert!(server.driver.is_some(), "driver must be configured");
    }

    #[tokio::test]
    async fn mcp_server_configure_without_api_key_still_populates_driver() {
        let mut config = test_config();
        config.api_key = None;
        let server =
            ZoteroMcpServer::new().configure(&config).await.expect("configure should succeed even without API key");
        assert!(server.driver.is_some(), "driver must still be configured without an API key");
    }

    // ===================================================================
    // Task 4.1: library_context() produces the correct source field
    // ===================================================================
    // Read handlers call `self.library_context("local-api", version)`.
    // Write handlers go through `build_write_envelope` which calls
    // `server.library_context("web-api", version)`.
    // These tests exercise the actual method, not manually constructed structs.

    #[tokio::test]
    async fn library_context_for_reads_sets_local_api_source() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        let ctx = server
            .library_context("local-api", Some(42))
            .expect("library_context should succeed on a configured server");
        assert_eq!(ctx.source, "local-api");
        assert_eq!(ctx.library.library_type, "users");
        assert_eq!(ctx.library.id, "0");
        assert_eq!(ctx.library_version, Some(42));
    }

    #[tokio::test]
    async fn library_context_for_writes_sets_web_api_source() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        let ctx =
            server.library_context("web-api", Some(99)).expect("library_context should succeed on a configured server");
        assert_eq!(ctx.source, "web-api");
        assert_eq!(ctx.library.library_type, "users");
        assert_eq!(ctx.library.id, "0");
        assert_eq!(ctx.library_version, Some(99));
    }

    #[tokio::test]
    async fn library_context_supports_missing_version() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        let ctx =
            server.library_context("local-api", None).expect("library_context should succeed on a configured server");
        assert!(ctx.library_version.is_none(), "library_version should be None when not provided");
    }

    #[test]
    fn library_context_fails_on_unconfigured_server() {
        let server = ZoteroMcpServer::new();
        assert!(
            server.library_context("local-api", None).is_err(),
            "library_context must fail on an unconfigured server"
        );
    }

    // ===================================================================
    // Task 4.1: build_write_envelope always sets web-api source
    // ===================================================================
    // This exercises the actual envelope builder used by all write handlers.

    #[tokio::test]
    async fn build_write_envelope_sets_web_api_source() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        let envelope =
            build_write_envelope(&server, &[], &WriteOptions::default(), "items").expect("envelope should build");
        assert_eq!(envelope.context.source, "web-api", "write envelope must route through web-api");
    }

    #[tokio::test]
    async fn build_write_envelope_with_empty_outcomes_has_zero_results() {
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        let envelope =
            build_write_envelope(&server, &[], &WriteOptions::default(), "items").expect("envelope should build");
        assert!(envelope.results.is_empty());
        assert!(envelope.partial_failures.is_empty());
        assert!(!envelope.summary.is_empty(), "summary must be non-empty even with zero operations");
    }

    // ===================================================================
    // Task 4.2: Text mirror verification — strong assertions
    // ===================================================================
    // Every tool returns a text mirror (the summary field) as MCP text content
    // alongside the structured JSON content. These tests verify:
    //   1. The first content block is a Text block whose text equals the summary.
    //   2. The second content block is a Text block whose text is valid JSON.
    //   3. The JSON deserializes and contains the required top-level fields.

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
    fn read_result_success_text_mirror_equals_summary() {
        let summary = "Found 3 items";
        let result = SearchItemsResult {
            summary: summary.into(),
            context: test_context("local-api"),
            items: vec![],
            page: None,
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = read_result_success(result);
        assert_eq!(tool_result.content.len(), 2, "read result must have exactly text + JSON");
        // First block: text mirror — must equal the summary.
        match &tool_result.content[0] {
            ContentBlock::Text(tc) => assert_eq!(tc.text, summary, "text mirror must equal summary"),
            other => panic!("expected Text content block, got {other:?}"),
        }
    }

    #[test]
    fn read_result_success_json_block_contains_required_fields() {
        let result = SearchItemsResult {
            summary: "Found 3 items".into(),
            context: test_context("local-api"),
            items: vec![],
            page: None,
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = read_result_success(result);
        // Second block: JSON-serialized structured result.
        let json_text = match &tool_result.content[1] {
            ContentBlock::Text(tc) => &tc.text,
            other => panic!("expected Text content block (JSON), got {other:?}"),
        };
        let json: serde_json::Value = serde_json::from_str(json_text).expect("second content block must be valid JSON");
        // Verify required top-level fields per the spec.
        assert!(json.get("summary").is_some(), "JSON must have 'summary'");
        assert!(json.get("context").is_some(), "JSON must have 'context'");
        assert!(json.get("items").is_some(), "JSON must have 'items'");
        assert!(json.get("warnings").is_some(), "JSON must have 'warnings'");
        assert!(json.get("partial_failures").is_some(), "JSON must have 'partial_failures'");
        // Verify context sub-fields.
        let context = json.get("context").expect("context must exist");
        assert!(context.get("library").is_some(), "context must have 'library'");
        assert!(context.get("source").is_some(), "context must have 'source'");
    }

    #[test]
    fn write_result_success_text_mirror_equals_summary() {
        let summary = "1 succeeded, 0 conflicted, 0 failed of 1 items operation(s)";
        let envelope = WriteResultEnvelope {
            summary: summary.into(),
            context: test_context("web-api"),
            results: vec![],
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = write_result_success(envelope);
        assert_eq!(tool_result.content.len(), 2, "write result must have exactly text + JSON");
        match &tool_result.content[0] {
            ContentBlock::Text(tc) => assert_eq!(tc.text, summary, "text mirror must equal summary"),
            other => panic!("expected Text content block, got {other:?}"),
        }
    }

    #[test]
    fn write_result_success_json_block_contains_required_fields() {
        let envelope = WriteResultEnvelope {
            summary: "1 succeeded".into(),
            context: test_context("web-api"),
            results: vec![],
            warnings: vec![],
            partial_failures: vec![],
        };
        let tool_result = write_result_success(envelope);
        let json_text = match &tool_result.content[1] {
            ContentBlock::Text(tc) => &tc.text,
            other => panic!("expected Text content block (JSON), got {other:?}"),
        };
        let json: serde_json::Value = serde_json::from_str(json_text).expect("second content block must be valid JSON");
        assert!(json.get("summary").is_some(), "JSON must have 'summary'");
        assert!(json.get("context").is_some(), "JSON must have 'context'");
        assert!(json.get("results").is_some(), "JSON must have 'results'");
        assert!(json.get("warnings").is_some(), "JSON must have 'warnings'");
        assert!(json.get("partial_failures").is_some(), "JSON must have 'partial_failures'");
    }

    // ===================================================================
    // Task 4.3: Native search remains separate from semantic search
    // ===================================================================
    // zotero_search_items calls only ZoteroReadService::search_items_advanced()
    // which uses the Zotero local API. No Qdrant/semantic-search code is
    // imported or called. The SearchItemsResult type contains only Zotero
    // native types — no embedding or vector references.

    #[test]
    fn search_items_result_json_has_no_semantic_fields() {
        // SearchItemsResult can be constructed without any semantic-search
        // imports. Its serialized form must not contain Qdrant, embedding,
        // or vector references.
        let result = SearchItemsResult {
            summary: "test".into(),
            context: test_context("local-api"),
            items: vec![],
            page: None,
            warnings: vec![],
            partial_failures: vec![],
        };
        let json = serde_json::to_string(&result).expect("should serialize");
        assert!(!json.contains("qdrant"), "search result must not reference Qdrant");
        assert!(!json.contains("embedding"), "search result must not reference embeddings");
        assert!(!json.contains("vector"), "search result must not reference vectors");
    }

    #[tokio::test]
    async fn mcp_server_has_no_semantic_search_fields() {
        // Router state remains narrowly scoped to a single configured driver.
        // Semantic-search state must not be introduced here.
        let server = ZoteroMcpServer::new().configure(&test_config()).await.expect("configure should succeed");
        assert!(server.driver.is_some(), "driver must exist and be configured");
    }

    #[tokio::test]
    async fn router_handlers_dispatch_to_driver_services() {
        let api_key = "test-key";
        let mock_server = httpmock::MockServer::start();
        mock_local_versions_ok(&mock_server);
        mock_remote_auth_ok(&mock_server, api_key);
        mock_remote_versions_ok(&mock_server, api_key);

        let items = vec![item("ABCD2345", 11, "book", "Router Search Hit")];
        let search_mock = mock_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("router").zotero_api_version(3);
            then.ok(&items).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11");
        });

        let collections = vec![types::Collection {
            data: types::CollectionData {
                key: Some("COLL1234".into()),
                name: "Router Collection".into(),
                parent_collection: None,
                relations: None,
                version: Some(4),
            },
            key: "COLL1234".into(),
            library: None,
            links: None,
            meta: None,
            version: 4,
        }];
        let collections_mock = mock_server.list_collections(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
            then.ok(&collections).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
        });

        let get_item_mock = mock_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ABCD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&item("ABCD2345", 11, "book", "Router Search Hit"))
                .into_inner()
                .header(LAST_MODIFIED_VERSION_HEADER, "11");
        });

        let write_item_mock = mock_server.create_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key(api_key).zotero_api_version(3);
            let mut response = types::MultiWriteResponse::default();
            response.success.insert("0".into(), "NEWITEM1".into());
            then.ok(&response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12");
        });

        let write_attachment_mock = mock_server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ATTACH99".parse().expect("valid key"))
                .if_unmodified_since_version(5)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13");
        });

        // Mock-server tests must not inherit the production throttle/backoff
        // policies — they exercise routing/dispatch, not rate limiting.
        let server = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some(api_key)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed");

        let search_result = server
            .zotero_search_items(Parameters(SearchItemsParams {
                query: SearchQuery {
                    text: "router".into(),
                    mode: SearchMode::TitleCreatorYear,
                },
                filters: SearchFilters::default(),
                sort: None,
                page: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("search handler should succeed");
        assert_eq!(search_result.content.len(), 2);

        let list_collections_result = server
            .zotero_list_collections(Parameters(ListCollectionsParams {
                scope: None,
                page: None,
                include: CollectionInclude::default(),
            }))
            .await
            .expect("list_collections handler should succeed");
        assert_eq!(list_collections_result.content.len(), 2);

        let get_items_result = server
            .zotero_get_items(Parameters(GetItemsParams {
                item_keys: vec!["ABCD2345".into()],
                include: GetItemsInclude::default(),
            }))
            .await
            .expect("get_items handler should succeed");
        assert_eq!(get_items_result.content.len(), 2);

        let write_items_result = server
            .zotero_write_items(Parameters(WriteItemsParams {
                operations: vec![ItemOperation::CreateItem {
                    item: serde_json::json!({"itemType": "book", "title": "Created by router test"}),
                }],
                options: None,
            }))
            .await
            .expect("write_items handler should succeed");
        assert_eq!(write_items_result.content.len(), 2);

        let write_attachments_result = server
            .zotero_write_attachments(Parameters(WriteAttachmentsParams {
                operations: vec![AttachmentOperation::TrashAttachment {
                    attachment_key: "ATTACH99".into(),
                    expected_version: 5,
                }],
                options: None,
            }))
            .await
            .expect("write_attachments handler should succeed");
        assert_eq!(write_attachments_result.content.len(), 2);

        assert_eq!(search_mock.calls(), 1, "search handler must dispatch to list_items");
        assert_eq!(collections_mock.calls(), 1, "list_collections handler must dispatch to list_collections");
        assert_eq!(get_item_mock.calls(), 1, "get_items handler must dispatch to get_item");
        assert_eq!(write_item_mock.calls(), 1, "write_items handler must dispatch to create_items");
        assert_eq!(write_attachment_mock.calls(), 1, "write_attachments handler must dispatch to delete_item");
    }

    #[tokio::test]
    async fn attachment_fulltext_no_fulltext_404_is_graceful_not_error() {
        // The Zotero API documents `404 Not Found` from `GET /items/{key}/fulltext`
        // as the expected "no full-text content was found" response (e.g. a PDF
        // that has not been OCR'd/indexed yet). `zotero_get_attachment_content`
        // with `content.kind = fulltext` must surface that as a structured
        // `NoFulltext` result with a warning — not as a hard JSON-RPC error —
        // consistent with how `zotero_get_items` `include.fulltext` downgrades
        // the same condition.
        let api_key = "test-key";
        let mock_server = httpmock::MockServer::start();
        mock_local_versions_ok(&mock_server);

        let fulltext_not_found = mock_server.get_item_fulltext(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"U7A79KB9".parse().expect("valid key"))
                .zotero_api_version(3);
            then.not_found();
        });

        let server = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some(api_key)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed");

        let result = server
            .zotero_get_attachment_content(Parameters(GetAttachmentContentParams {
                target: AttachmentTarget {
                    kind: AttachmentTargetKind::AttachmentKey,
                    attachment_key: Some("U7A79KB9".into()),
                    parent_item_key: None,
                    selection_mode: AttachmentSelectionMode::default(),
                },
                content: AttachmentContent {
                    kind: AttachmentContentKind::Fulltext,
                },
                page: None,
            }))
            .await
            .expect("fulltext handler should return Ok (not a hard error)");

        // The handler must not produce an error result.
        assert!(
            result.is_error != Some(true),
            "no-fulltext 404 must not become a hard MCP error, got: {:?}",
            result.content
        );

        let json = structured_json(&result);
        assert_eq!(json["attachment"]["kind"], "NoFulltext", "full JSON: {json}");
        assert!(
            json["attachment"]["message"].as_str().unwrap().contains("404"),
            "NoFulltext message should explain the 404: {json}"
        );
        assert_eq!(json["warnings"].as_array().map(Vec::len), Some(1), "full JSON: {json}");

        assert_eq!(fulltext_not_found.calls(), 1, "fulltext handler must dispatch to get_item_fulltext");
    }

    #[tokio::test]
    async fn attachment_content_non_attachment_target_returns_graceful_no_attachment() {
        // When `target.kind = attachment_key` names a non-attachment item (e.g.
        // a journal article), `zotero_get_attachment_content` must NOT return it
        // as attachment content — it should return a graceful `NoAttachment`
        // result rather than pretending the item is an attachment.
        let api_key = "test-key";
        let mock_server = httpmock::MockServer::start();
        mock_local_versions_ok(&mock_server);

        let get_item_mock = mock_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"DE2W7A4Z".parse().expect("valid key"))
                .zotero_api_version(3);
            // The target is a journal article, NOT an attachment.
            then.ok(&item("DE2W7A4Z", 11, "journalArticle", "Not an attachment"))
                .into_inner()
                .header(LAST_MODIFIED_VERSION_HEADER, "11");
        });

        let server = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some(api_key)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed");

        let result = server
            .zotero_get_attachment_content(Parameters(GetAttachmentContentParams {
                target: AttachmentTarget {
                    kind: AttachmentTargetKind::AttachmentKey,
                    attachment_key: Some("DE2W7A4Z".into()),
                    parent_item_key: None,
                    selection_mode: AttachmentSelectionMode::default(),
                },
                content: AttachmentContent {
                    kind: AttachmentContentKind::Metadata,
                },
                page: None,
            }))
            .await
            .expect("handler should return Ok (not a hard error)");

        assert!(
            result.is_error != Some(true),
            "non-attachment target must not become a hard error, got: {:?}",
            result.content
        );
        let json = structured_json(&result);
        assert_eq!(json["attachment"]["kind"], "NoAttachment", "full JSON: {json}");
        assert!(
            json["attachment"]["message"].as_str().unwrap().contains("not an attachment"),
            "NoAttachment message should explain the type mismatch: {json}"
        );
        assert_eq!(json["warnings"].as_array().map(Vec::len), Some(1), "full JSON: {json}");
        assert_eq!(get_item_mock.calls(), 1, "handler must dispatch to get_item");
    }

    #[tokio::test]
    async fn attachment_content_parent_with_no_attachments_is_graceful_no_attachment() {
        // When `target.kind = parent_item` resolves to a parent that has no
        // attachment children, `zotero_get_attachment_content` must return a
        // graceful `NoAttachment` result rather than a hard error.
        let api_key = "test-key";
        let mock_server = httpmock::MockServer::start();
        mock_local_versions_ok(&mock_server);

        let children_mock = mock_server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"EKB3IHEJ".parse().expect("valid key"))
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "20");
        });

        let server = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some(api_key)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed");

        let result = server
            .zotero_get_attachment_content(Parameters(GetAttachmentContentParams {
                target: AttachmentTarget {
                    kind: AttachmentTargetKind::ParentItem,
                    attachment_key: None,
                    parent_item_key: Some("EKB3IHEJ".into()),
                    selection_mode: AttachmentSelectionMode::default(),
                },
                content: AttachmentContent {
                    kind: AttachmentContentKind::FileReference,
                },
                page: None,
            }))
            .await
            .expect("handler should return Ok (not a hard error)");

        assert!(
            result.is_error != Some(true),
            "parent-with-no-attachments must not become a hard error, got: {:?}",
            result.content
        );
        let json = structured_json(&result);
        assert_eq!(json["attachment"]["kind"], "NoAttachment", "full JSON: {json}");
        assert_eq!(json["warnings"].as_array().map(Vec::len), Some(1), "full JSON: {json}");
        assert_eq!(children_mock.calls(), 1, "handler must dispatch to list_item_children");
    }

    #[tokio::test]
    async fn read_handlers_report_local_and_remote_context_sources() {
        let api_key = "test-key";

        let local_server = httpmock::MockServer::start();
        mock_local_versions_ok(&local_server);
        let local_search = local_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("local").zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "21");
        });

        let local_router = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&local_server.base_url(), &local_server.base_url(), Some(api_key)),
                TransportEnablement {
                    local: true,
                    remote: false,
                },
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("local-only configure should succeed");

        let local_result = local_router
            .zotero_search_items(Parameters(SearchItemsParams {
                query: SearchQuery {
                    text: "local".into(),
                    mode: SearchMode::TitleCreatorYear,
                },
                filters: SearchFilters::default(),
                sort: None,
                page: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("local read should succeed");
        let local_json = structured_json(&local_result);
        assert_eq!(local_json["context"]["source"], "local-api");
        assert_eq!(local_search.calls(), 1);

        let remote_server = httpmock::MockServer::start();
        mock_remote_auth_ok(&remote_server, api_key);
        mock_remote_versions_ok(&remote_server, api_key);
        let remote_search = remote_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("remote").zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "31");
        });

        let remote_router = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&remote_server.base_url(), &remote_server.base_url(), Some(api_key)),
                TransportEnablement {
                    local: false,
                    remote: true,
                },
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("remote-only configure should succeed");

        let remote_result = remote_router
            .zotero_search_items(Parameters(SearchItemsParams {
                query: SearchQuery {
                    text: "remote".into(),
                    mode: SearchMode::TitleCreatorYear,
                },
                filters: SearchFilters::default(),
                sort: None,
                page: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("remote read should succeed");
        let remote_json = structured_json(&remote_result);
        assert_eq!(remote_json["context"]["source"], "web-api");
        assert_eq!(remote_search.calls(), 1);
    }

    #[tokio::test]
    async fn read_handler_returns_error_when_no_backend_is_usable() {
        let router = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls("http://127.0.0.1:1", "http://127.0.0.1:2", None),
                TransportEnablement {
                    local: false,
                    remote: false,
                },
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed with transports disabled");

        let result = router
            .zotero_search_items(Parameters(SearchItemsParams {
                query: SearchQuery {
                    text: "none".into(),
                    mode: SearchMode::TitleCreatorYear,
                },
                filters: SearchFilters::default(),
                sort: None,
                page: None,
                include: SearchInclude::default(),
            }))
            .await;

        assert!(result.is_err(), "read handler must return an MCP error when no read backend is available");
    }

    #[tokio::test]
    async fn read_error_from_selected_local_backend_does_not_retry_remote() {
        let api_key = "test-key";

        let local_server = httpmock::MockServer::start();
        mock_local_versions_ok(&local_server);
        let local_search_fail = local_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("boom").zotero_api_version(3);
            then.into_inner().status(500);
        });

        let remote_server = httpmock::MockServer::start();
        mock_remote_auth_ok(&remote_server, api_key);
        mock_remote_versions_ok(&remote_server, api_key);
        let remote_search = remote_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("boom").zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "40");
        });

        let router = ZoteroMcpServer::new()
            .configure_with_policies(
                &config_at_urls(&local_server.base_url(), &remote_server.base_url(), Some(api_key)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure should succeed");

        let result = router
            .zotero_search_items(Parameters(SearchItemsParams {
                query: SearchQuery {
                    text: "boom".into(),
                    mode: SearchMode::TitleCreatorYear,
                },
                filters: SearchFilters::default(),
                sort: None,
                page: None,
                include: SearchInclude::default(),
            }))
            .await;

        assert!(result.is_err(), "selected local read errors must surface as MCP errors");
        assert!(local_search_fail.calls() >= 1, "selected local backend must be used for the failing operation");
        assert_eq!(remote_search.calls(), 0, "handler must not retry the operation through remote backend");
    }
}
