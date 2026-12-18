//! MCP tool routing and handler adaptation.
//!
//! This module owns the MCP-server struct ([`ZoteroLibraryTools`], aliased as
//! [`LaboroServer`]) and its router handlers — the thin adapters that parse
//! typed request parameters, delegate to the shared [`ZoteroDriver`] selection
//! boundary, and wrap results into structured MCP responses. It also owns the
//! result-shaping helpers (`success`, cursor/error mapping, write envelope
//! construction).
//!
//! ## Thin Adapter Rule (ARCHITECTURE.md invariant #1)
//!
//! Every tool handler here is a thin adapter: it parses typed parameters,
//! delegates to the shared [`ZoteroDriver`] selection boundary, and wraps the
//! result into a structured MCP response. Reads resolve through
//! `SelectedReadService` (local-first with authenticated remote fallback);
//! writes resolve through the authenticated remote write service. No business
//! logic lives here — the `index` subcommand reuses the same lower layers
//! without going through MCP.
//!
//! ## Dependency direction
//!
//! Handlers depend only on curated Zotero contracts and model types
//! ([`super::models`]). They must not import generated SDK types or
//! reconstruct transport/client selection (design decision #3).

use std::sync::Arc;

use rmcp::service::RequestContext;
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, handler::server::wrapper::Parameters, model::*, tool,
    tool_handler, tool_router,
};

use crate::semantic::search::{SearchError, Searcher, SemanticFilters};
use crate::semantic::usage_log::{Context as UsageContext, UsageLog};

use crate::zotero::TransportEnablement;
use crate::zotero::ZoteroDriver;
use crate::zotero::client::ClientPolicies;
use crate::zotero::config::ZoteroConfig;
use crate::zotero::indexing_source::{ItemSelector, is_canonical_attachment_key};
use crate::zotero::translation::client::TranslatorClient;
use crate::zotero::translation::operation::{self, EnrichRequest, EnrichTarget, LookupRequest, OperationError, Report};
use crate::zotero::transport::ZoteroApiError;
use crate::zotero::{ReadError, WriteOutcome, WriteOutcomeStatus};

use super::models::*;
use super::resources::{self, DocumentStore};
use crate::zotero::item_schema::ItemTypeCatalog;
// =========================================================================
// Server
// =========================================================================

/// MCP server exposing Zotero read and write tools as thin adapters over the
/// shared [`ZoteroDriver`] and its selected services.
///
/// The server holds one verified driver. Tool handlers delegate through that
/// driver and wrap results into structured MCP responses that preserve Zotero
/// version context. Read handlers use the actual selected backend (`local-api`
/// when available, otherwise `web-api`); write handlers use the write backend the
/// driver selects once per call (`local-api` when the local API can write and is
/// authorised, otherwise `web-api`; ARCHITECTURE.md invariant #8). The backend is
/// the user's choice (`laboro mcp --write-backend`, `[zotero].write_backend`);
/// no tool takes a backend parameter.
///
/// ## Active Library Context
///
/// The active Zotero library identity is owned by the driver. Core tool inputs
/// do NOT accept per-call `library_id` or `library_type`. Every tool result
/// includes the active library identity in its `context` field.
///
/// ## Construction
///
/// A server only exists with a driver: [`new`](LaboroServer::new) takes an
/// already-built [`ZoteroDriver`], and [`connect`](LaboroServer::connect)
/// builds one from a [`ZoteroConfig`] (async — it verifies the local and
/// remote transports). Tool metadata is compiled by the `#[tool_router]` macro
/// and is available without a server via
/// [`ZoteroLibraryTools::tool_router()`].
#[derive(Clone)]
pub struct ZoteroLibraryTools {
    /// The [`ZoteroDriver`] that owns the verified typed clients and read/write
    /// service selection.
    pub(super) driver: ZoteroDriver,
    /// The semantic search backend, or why it is unavailable. Built at startup without any
    /// network access, so an unreachable Qdrant never blocks the other tools.
    semantic: Result<Arc<Searcher>, String>,
    /// The MinerU result cache for content resources, when configured.
    pub(super) documents: Option<DocumentStore>,
    /// The Zotero item-type catalog, fetched lazily once per process.
    pub(super) schema: Arc<tokio::sync::OnceCell<ItemTypeCatalog>>,
    /// The translation-server client behind the metadata translation tools, or why it is
    /// unavailable.
    translator: Result<Arc<TranslatorClient>, String>,
    /// Where `zotero_semantic_search` records what it spent; `None` disables the log.
    usage_log: Option<UsageLog>,
}

impl ZoteroLibraryTools {
    /// Creates a server over an already-constructed driver, with semantic search unavailable.
    pub fn new(driver: ZoteroDriver) -> Self {
        Self {
            driver,
            semantic: Err("semantic search is not configured: declare an index and a retrieval profile \
                           ([indexes.NAME], [retrieval.NAME] and [retrieval].default; `laboro config init` prints an \
                           example)"
                .to_owned()),
            documents: None,
            schema: Arc::default(),
            translator: Err("metadata translation is not configured".to_owned()),
            usage_log: None,
        }
    }

    /// Records what semantic searches spend in the usage log.
    pub(crate) fn with_usage_log(mut self, log: Option<UsageLog>) -> Self {
        self.usage_log = log;
        self
    }

    /// Enables the metadata translation tools with a translation-server client.
    pub(crate) fn with_translator(mut self, translator: Result<TranslatorClient, String>) -> Self {
        self.translator = translator.map(Arc::new);
        self
    }

    /// Lets the write tools write through the local API (Zotero 10), keeping persistent local API
    /// keys in `keys`, with `backend` deciding where writes go for the whole session.
    pub(crate) fn with_local_writes(
        mut self,
        keys: crate::zotero::local_write::LocalKeyStore,
        backend: crate::zotero::driver::WriteBackend,
    ) -> Self {
        self.driver = self.driver.with_local_writes(keys).with_write_backend(backend);
        self
    }

    /// Enables the document content resources over the MinerU result cache.
    pub(crate) fn with_documents(mut self, documents: DocumentStore) -> Self {
        self.documents = Some(documents);
        self
    }

    /// The configured profiles; empty while semantic search is unavailable.
    pub(super) fn profiles(&self) -> crate::semantic::profiles::Profiles {
        self.semantic.as_ref().map(|searcher| searcher.profiles().clone()).unwrap_or_default()
    }

    /// Enables `zotero_semantic_search` with a backend, or records why it is unavailable.
    pub(crate) fn with_semantic(mut self, semantic: Result<Searcher, String>) -> Self {
        self.semantic = semantic.map(Arc::new);
        self
    }

    /// Builds a driver from a [`ZoteroConfig`] with all transports enabled and
    /// default client policies, then wraps it in a server.
    pub async fn connect(config: &ZoteroConfig) -> anyhow::Result<Self> {
        Self::connect_with_policies(config, TransportEnablement::all(), &ClientPolicies::default()).await
    }

    /// Builds a driver with explicit transport enablement and client execution
    /// policies, then wraps it in a server.
    pub async fn connect_with_policies(
        config: &ZoteroConfig,
        enablement: TransportEnablement,
        policies: &ClientPolicies,
    ) -> anyhow::Result<Self> {
        let driver = ZoteroDriver::new_with_policies(config, enablement, policies)
            .await
            .map_err(|e| anyhow::anyhow!("failed to configure Zotero driver: {e}"))?;
        Ok(Self::new(driver))
    }

    /// Returns the selected read service (local-first, remote fallback), or an
    /// MCP error when no usable read backend exists.
    pub(super) fn read_service(&self) -> Result<crate::zotero::driver::SelectedReadService<'_>, McpError> {
        self.driver.read_service().map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    /// Selects the write service of one tool call, before its first write: a dry run only names
    /// the backend it would use and never asks Zotero for a key. A denied local authorisation is
    /// an error that names the server flag and the configuration key selecting the web API.
    async fn write_service(
        &self,
        options: &WriteOptions,
    ) -> Result<crate::zotero::driver::SelectedWriteService<'_>, McpError> {
        let selected = if options.dry_run {
            self.driver.dry_run_write_service()
        } else {
            self.driver.write_service().await
        };
        selected.map_err(|e| McpError::internal_error(e.to_string(), None))
    }

    /// The translation-server client, or an MCP error naming why it is unavailable.
    fn translator(&self) -> Result<&TranslatorClient, McpError> {
        self.translator.as_deref().map_err(|message| McpError::internal_error(message.clone(), None))
    }

    /// Wraps a translation report into the write-tool envelope: per-item failures become
    /// `partial_failures`, and a preview says how to write.
    fn translation_envelope<T>(
        &self,
        report: &Report<T>,
        summary: String,
        failures: impl Iterator<Item = PartialFailure>,
        preview_hint: Option<&str>,
    ) -> Envelope {
        let mut warnings = report.warnings.clone();
        warnings.extend(preview_hint.map(str::to_owned));
        Envelope {
            warnings,
            partial_failures: failures.collect(),
            ..Envelope::new(summary, self.library_context(report.source, report.version))
        }
    }

    /// Returns the active library identity for tool result context.
    fn library_context(&self, source: &str, library_version: Option<i64>) -> ToolContext {
        ToolContext {
            library: self.driver.library_identity(),
            source: source.to_owned(),
            library_version,
        }
    }

    /// Builds a [`GetAttachmentContentResult`] response. `warnings` is empty for a
    /// normal result; the graceful "nothing to return" outcomes carry their
    /// reason as a warning.
    fn attachment_response(
        &self,
        source: &str,
        library_version: Option<i64>,
        summary: String,
        attachment: AttachmentResult,
        warnings: Vec<String>,
    ) -> CallToolResult {
        let result = GetAttachmentContentResult {
            envelope: Envelope {
                warnings,
                ..Envelope::new(summary, self.library_context(source, library_version))
            },
            attachment,
        };
        success(&result.envelope.summary, &result)
    }

    /// Builds a graceful, non-error response indicating that the request did not
    /// resolve to an attachment item.
    ///
    /// Used when the supplied `attachment_key` names a non-attachment item or a
    /// parent item has no attachment children. Lets callers treat "no attachment
    /// available" as a normal outcome rather than a hard MCP error.
    fn no_attachment_result(&self, source: &str, requested_key: &str, reason: &str) -> CallToolResult {
        self.attachment_response(
            source,
            None,
            format!("No attachment available for {requested_key}"),
            AttachmentResult::NoAttachment {
                message: reason.to_owned(),
            },
            vec![reason.to_owned()],
        )
    }
}

pub type LaboroServer = ZoteroLibraryTools;

#[tool_router(vis = "pub")]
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
            limit: params.page.as_ref().and_then(Page::limit),
            cursor: params.page.as_ref().and_then(Page::cursor),
        };

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.search_items_advanced(&search_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version);
        let page = page_info(params.page.as_ref(), resp.total_results, resp.data.len())?;

        let mut warnings = Vec::new();
        if params.filters.collection_keys.len() > 1 {
            warnings.push(format!(
            "Multiple collection keys ({}) not supported in v1 — collection filter was applied to the first key only",
            params.filters.collection_keys.len()
        ));
        }

        let result = SearchItemsResult {
            envelope: Envelope {
                warnings,
                ..Envelope::new(format!("Found {} item(s) matching '{}'", page.returned, params.query.text), context)
            },
            items: resp.data,
            page: Some(page),
        };
        Ok(success(&result.envelope.summary, &result))
    }

    /// Searches the indexed PDF passages by meaning.
    ///
    /// Distinct from `zotero_search_items` (native metadata search): this runs a configured
    /// retrieval profile over the points written by `laboro index sync`. Hits carry everything
    /// needed to cite them from the Qdrant payload; no Zotero request is made.
    #[tool(description = "Search the indexed library by meaning or keywords with a retrieval profile: returns the \
                       best matching passages (level chunk: item key, title, creators, year, pages, text) or papers \
                       (level document: item fields and abstract), as the profile defines. `profile` picks one of \
                       the configured profiles (see the server instructions and \
                       laboro://docs/semantic/retrieval-profiles); it defaults to the server's default profile. \
                       `score` comes from the profile's last stage (similarity, fused or reranker score) and \
                       compares only within one response. Optional filters (item keys, item types, tags, \
                       collection, creator, year range) are ANDed; reference lists are excluded unless \
                       include_bibliography is set. Use the returned item_key with zotero_get_items. Requires \
                       `laboro index sync` to have run.")]
    async fn zotero_semantic_search(
        &self,
        Parameters(params): Parameters<SemanticSearchParams>,
    ) -> Result<CallToolResult, McpError> {
        let query = params.validated_query().map_err(|message| McpError::invalid_params(message, None))?.to_owned();
        let searcher = self.semantic.as_ref().map_err(|message| McpError::invalid_params(message.clone(), None))?;
        let filters = SemanticFilters {
            item_keys: params.item_keys,
            item_types: params.item_types,
            tags: params.tags,
            collection_key: params.collection_key,
            creator: params.creator,
            year_from: params.year_from,
            year_to: params.year_to,
            include_bibliography: params.include_bibliography,
        };
        let searched =
            searcher.search(&query, params.limit, &filters, params.profile.as_deref()).await.map_err(|error| {
                match error {
                    SearchError::CollectionMissing {
                        ..
                    } => McpError::resource_not_found(error.to_string(), None),
                    SearchError::UnknownProfile {
                        ..
                    } => McpError::invalid_params(error.to_string(), None),
                    _ => McpError::internal_error(error.to_string(), None),
                }
            })?;
        if let Some(log) = &self.usage_log {
            log.record(&searched.spent, &UsageContext::now("mcp", Some("zotero_semantic_search"))).await;
        }
        let profile =
            searcher.profile(params.profile.as_deref()).map(|profile| profile.name.clone()).unwrap_or_default();
        let result = SemanticSearchResult {
            envelope: Envelope::new(
                format!("Found {} hit(s) matching '{query}' with profile {profile}", searched.hits.len()),
                self.library_context("qdrant", None),
            ),
            hits: searched.hits,
        };
        Ok(success(&result.envelope.summary, &result))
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

        let context = self.library_context(source, library_version);

        // Note: tags, collections, and relations are already embedded in the
        // item's `data` field — no extra API call needed. The include flags
        // for those are effectively always satisfied.

        let result = GetItemsResult {
            envelope: Envelope {
                warnings,
                partial_failures: failures,
                ..Envelope::new(
                    format!("Retrieved {} of {} requested item(s)", bundles.len(), params.item_keys.len()),
                    context,
                )
            },
            items: bundles,
        };
        Ok(success(&result.envelope.summary, &result))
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
            limit: params.page.as_ref().and_then(Page::limit),
            cursor: params.page.as_ref().and_then(Page::cursor),
        };

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.list_collections_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version);
        let page = page_info(params.page.as_ref(), resp.total_results, resp.data.len())?;

        let result = ListCollectionsResult {
            envelope: Envelope::new(format!("Found {} collection(s)", page.returned), context),
            collections: resp.data,
            page: Some(page),
        };
        Ok(success(&result.envelope.summary, &result))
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
            limit: params.page.as_ref().and_then(Page::limit),
            cursor: params.page.as_ref().and_then(Page::cursor),
        };

        let svc = self.read_service()?;
        let source = svc.source_label();
        let resp = svc.list_tags_paged(&list_params).await.map_err(map_read_error)?;

        let context = self.library_context(source, resp.library_version);
        let page = page_info(params.page.as_ref(), resp.total_results, resp.data.len())?;

        let mut warnings = Vec::new();
        if filters.and_then(|f| f.item_type.as_ref()).is_some() {
            warnings.push("item_type filter on tags is not supported in v1 — filter ignored".to_string());
        }

        let result = ListTagsResult {
            envelope: Envelope {
                warnings,
                ..Envelope::new(format!("Found {} tag(s)", page.returned), context)
            },
            tags: resp.data,
            page: Some(page),
        };
        Ok(success(&result.envelope.summary, &result))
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
                        let reason = format!("No attachment resolved for parent item {parent_key}: {}", e.0);
                        return Ok(self.no_attachment_result(source, &parent_key, &reason));
                    }
                    Err(e) => return Err(map_read_error(e)),
                }
            }
        };

        // Fetch content based on content.kind.
        let (attachment_result, library_version) = match params.content.kind {
            kind @ (AttachmentContentKind::Metadata | AttachmentContentKind::FileReference) => {
                let resp = svc.get_item(&attachment_key).await.map_err(map_read_error)?;
                if resp.data.data.item_type != "attachment" {
                    let reason = format!(
                        "Item {attachment_key} is of type '{}' and is not an attachment",
                        resp.data.data.item_type
                    );
                    return Ok(self.no_attachment_result(source, &attachment_key, &reason));
                }
                let item = resp.data;
                let attachment = if matches!(kind, AttachmentContentKind::Metadata) {
                    AttachmentResult::Metadata {
                        item,
                    }
                } else {
                    AttachmentResult::FileReference {
                        item,
                    }
                };
                (attachment, resp.library_version)
            }

            AttachmentContentKind::Fulltext => {
                match svc.get_item_fulltext(&attachment_key).await {
                    Ok(resp) => {
                        // `SelectedReadService::get_item_fulltext` already maps to the
                        // curated [`crate::zotero::contracts::FulltextContent`] contract;
                        // no SDK type reaches this handler.
                        let ft = resp.data;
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
                        let summary = format!("No full-text content is indexed for attachment {attachment_key}");
                        return Ok(self.attachment_response(
                            source,
                            None,
                            summary.clone(),
                            AttachmentResult::NoFulltext {
                                message: format!(
                                    "No full-text content was found for attachment {attachment_key} \
                                     (the Zotero API returned 404). The PDF may not have been OCR'd/indexed yet."
                                ),
                            },
                            vec![summary],
                        ));
                    }
                    Err(e) => return Err(map_read_error(e)),
                }
            }

            AttachmentContentKind::PageText => {
                return Ok(self.attachment_response(
                    source,
                    None,
                    "Page text extraction not yet supported".to_string(),
                    AttachmentResult::PageText {
                        message: "page_text content mode requires the OCR pipeline (not yet implemented)".to_string(),
                    },
                    vec!["page_text not yet supported — OCR pipeline pending".to_string()],
                ));
            }
        };

        Ok(self.attachment_response(
            source,
            library_version,
            format!("Retrieved attachment content for {attachment_key}"),
            attachment_result,
            Vec::new(),
        ))
    }

    // --- V1 Write tools ---

    /// Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(description = "Batch item mutations: create, patch, trash, notes, tags, relations, collection \
                          membership. Writes go to the local Zotero API when Zotero 10 or later runs and Laboro \
                          may write there, else to the web API; `context.source` names the API written to. \
                          Versions are per API: an `expected_version` must come from a read whose \
                          `context.source` is the API written to (local and web versions are unrelated; a \
                          version from the other API gets a conflict, which carries the current version of the \
                          API written to). The first local write may wait until the user allows Laboro in a \
                          Zotero prompt; if the user denies it, the call fails and nothing is written.")]
    async fn zotero_write_items(
        &self,
        Parameters(params): Parameters<WriteItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        // Validate: set + add/remove mutual exclusion for update_tags and update_collections.
        for op in &params.operations {
            validate_set_vs_incremental(op)?;
        }

        let options = params.options.unwrap_or_default();
        let svc = self.write_service(&options).await?;
        let outcomes = svc.execute_item_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "items");
        Ok(success(&envelope.envelope.summary, &envelope))
    }

    /// Batch collection mutations: create, rename, reparent, trash.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(description = "Batch collection mutations: create, rename, reparent, trash. Writes go to the local \
                          Zotero API when Zotero 10 or later runs and Laboro may write there, else to the web API; \
                          `context.source` names the API written to. Versions are per API: an `expected_version` \
                          must come from a read whose `context.source` is the API written to. The first local \
                          write may wait until the user allows Laboro in a Zotero prompt; if the user denies it, \
                          the call fails and nothing is written.")]
    async fn zotero_write_collections(
        &self,
        Parameters(params): Parameters<WriteCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = params.options.unwrap_or_default();
        let svc = self.write_service(&options).await?;
        let outcomes = svc.execute_collection_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "collections");
        Ok(success(&envelope.envelope.summary, &envelope))
    }

    /// Batch attachment operations: attach file, replace file, trash.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(description = "Batch attachment operations: attach file, replace file, trash. Writes go to the local \
                          Zotero API when Zotero 10 or later runs and Laboro may write there (files are stored by \
                          Zotero itself), else to the web API (files go to Zotero storage); `context.source` names \
                          the API written to. Versions are per API: an `expected_version` must come from a read \
                          whose `context.source` is the API written to. The first local write may wait until the \
                          user allows Laboro in a Zotero prompt; if the user denies it, the call fails and \
                          nothing is written.")]
    async fn zotero_write_attachments(
        &self,
        Parameters(params): Parameters<WriteAttachmentsParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = params.options.unwrap_or_default();
        let svc = self.write_service(&options).await?;
        let outcomes = svc.execute_attachment_operations(&params.operations, &options).await;

        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "attachments");
        Ok(success(&envelope.envelope.summary, &envelope))
    }

    // --- Metadata translation tools (reads local-first; writes through the selected write backend) ---

    /// Looks up identifiers with the Zotero translators and optionally adds them.
    #[tool(description = "Look up DOIs, ISBNs, PMIDs or arXiv IDs with Zotero's translators (the translation \
                       server) and optionally add them to the library. `add` defaults to false: nothing is \
                       written, and each result carries the translated item data (`item`) and whether the library \
                       already has it. With `add: true`, identifiers not yet in the library are created (in \
                       `collections`, with `tags`); one the library already holds is not created unless \
                       `allow_duplicate` is true. Result statuses: `found` (translated, not in the library; \
                       `add: true` would create it), `added` (created; `key` is the new item), `duplicate` (the \
                       library has it; `key` is the existing item), `not_found` (no metadata found), `invalid` \
                       (not a recognised identifier; nothing was sent), `failed` (see `message`). Child notes \
                       such as the arXiv comment are returned in `notes` but never created. Each new item also \
                       gets an open-access PDF when one is known (Zotero's open-access resolver for a DOI, arXiv \
                       for an arXiv ID); `pdf.status` is `would_attach` (preview; `version` and `url` say which \
                       PDF), `attached` (`key` is the attachment), `none_found` or `failed`. A PDF that cannot be \
                       attached never undoes the item. Writes go to the local Zotero API when Zotero 10 or later \
                       runs and Laboro may write there (the first write may wait until the user allows Laboro in \
                       a Zotero prompt; if the user denies it, the call fails and nothing is written), else to \
                       the web API; `context.source` names the API written to. Answers are cached for 7 days, so \
                       a preview followed by `add: true` looks each \
                       identifier up once; `refresh: true` asks the translation server again.")]
    async fn zotero_lookup_identifier(
        &self,
        Parameters(params): Parameters<LookupIdentifierParams>,
    ) -> Result<CallToolResult, McpError> {
        check_count("identifiers", params.identifiers.len())?;
        let translator = self.translator()?;
        let catalog = self.item_types().await?;
        let request = LookupRequest {
            identifiers: params.identifiers,
            add: params.add,
            allow_duplicate: params.allow_duplicate,
            collections: params.collections,
            tags: params.tags,
            refresh: params.refresh,
        };
        let report = operation::lookup(&self.driver, translator, catalog, &request, &|_| {})
            .await
            .map_err(map_operation_error)?;
        let counts = status_counts(report.results.iter().map(|result| status_name(&result.status)));
        let pdfs = pdf_counts(report.results.iter().filter_map(|result| result.pdf.as_ref()));
        let summary = format!("{} identifier(s): {counts}{pdfs}", report.results.len());
        let failures = report.results.iter().filter(|result| result.is_failure()).map(|result| PartialFailure {
            target: result.identifier.clone(),
            message: result.message.clone().unwrap_or_else(|| status_name(&result.status)),
            retryable: false,
        });
        let would_add = report.results.iter().any(|result| result.status == operation::LookupStatus::Found);
        let hint = (!request.add && would_add)
            .then_some("preview only: nothing was written or downloaded; set add: true to create (and attach PDFs)");
        let result = LookupIdentifierResult {
            envelope: self.translation_envelope(&report, summary, failures, hint),
            results: report.results,
        };
        Ok(success(&result.envelope.summary, &result))
    }

    /// Fills empty fields of library items from their identifiers.
    #[tool(description = "Fill empty metadata fields of library items from their DOI, ISBN, PMID or arXiv ID with \
                       Zotero's translators. Each entry of `items` names a library item by `key`, an `identifier` \
                       the library already holds, or both (the identifier then replaces the one read from the \
                       item). Only empty fields that the item's type has are filled; the item type, `extra`, \
                       tags, notes, collections, `accessDate` and `libraryCatalog` never change, and creators \
                       are filled only when the item has none. Non-empty values that differ from the translation \
                       are listed in `conflicts` and kept. `apply` defaults to false: nothing is written and \
                       `filled` shows what would be filled. With `apply: true` the fields are written, \
                       conditional on the item's version. Result statuses: `would_fill` (preview), `filled` \
                       (written; `version` is the new item version), `unchanged` (nothing to fill), `skipped` \
                       (no identifier, not a regular item, or no metadata found; see `message`), \
                       `not_in_library` (no item carries the identifier; add it with zotero_lookup_identifier), \
                       `conflict` (the item changed since it was read; nothing written, retry), `failed`. Items \
                       without a PDF attachment also get an open-access PDF when one is known: `pdf.status` is \
                       `present` (the item has one), `would_attach` (preview; `version` and `url` say which), \
                       `attached`, `none_found` or `failed`; the PDF never changes the item's status. Writes go \
                       to the local Zotero API when Zotero 10 or later runs and Laboro may write there (the first \
                       write may wait until the user allows Laboro in a Zotero prompt; if the user denies it, the \
                       call fails and nothing is written), else to the web API; each item's version is read from \
                       the API written to, and `context.source` names it. Answers are cached for 7 \
                       days, so a preview followed by `apply: true` looks each identifier up once; \
                       `refresh: true` asks the translation server again.")]
    async fn zotero_enrich_items(
        &self,
        Parameters(params): Parameters<EnrichItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        check_count("items", params.items.len())?;
        let mut targets = Vec::with_capacity(params.items.len());
        for target in params.items {
            let item = match target.key {
                Some(key) if is_canonical_attachment_key(&key) => Some(ItemSelector::Key(key)),
                Some(key) => {
                    return Err(McpError::invalid_params(
                        format!("{key:?} is not an item key (8 upper-case letters or digits)"),
                        None,
                    ));
                }
                None => None,
            };
            let label = match (&item, &target.identifier) {
                (Some(ItemSelector::Key(key)), _) => key.clone(),
                (_, Some(identifier)) => identifier.clone(),
                _ => return Err(McpError::invalid_params("each item needs a key, an identifier or both", None)),
            };
            targets.push(EnrichTarget {
                item,
                identifier: target.identifier,
                label,
            });
        }
        let translator = self.translator()?;
        let catalog = self.item_types().await?;
        let request = EnrichRequest {
            targets,
            apply: params.apply,
            refresh: params.refresh,
            ..EnrichRequest::default()
        };
        let report = operation::enrich(&self.driver, translator, catalog, &request, &|_| {})
            .await
            .map_err(map_operation_error)?;
        let counts = status_counts(report.results.iter().map(|result| status_name(&result.status)));
        let pdfs = pdf_counts(report.results.iter().filter_map(|result| result.pdf.as_ref()));
        let summary = format!("{} item(s): {counts}{pdfs}", report.results.len());
        let failures = report.results.iter().filter(|result| result.is_failure()).map(|result| PartialFailure {
            target: result.key.clone().or_else(|| result.selector.clone()).unwrap_or_default(),
            message: result.message.clone().unwrap_or_else(|| status_name(&result.status)),
            retryable: result.status == operation::EnrichStatus::Conflict,
        });
        let would_write = report.results.iter().any(|result| {
            result.status == operation::EnrichStatus::WouldFill
                || result.pdf.as_ref().is_some_and(|pdf| pdf.status == operation::PdfStatus::WouldAttach)
        });
        let hint = (!request.apply && would_write)
            .then_some("preview only: nothing was written or downloaded; set apply: true to fill (and attach PDFs)");
        let result = EnrichItemsResult {
            envelope: self.translation_envelope(&report, summary, failures, hint),
            results: report.results,
        };
        Ok(success(&result.envelope.summary, &result))
    }
}

/// Lists the configured profile names as the `profile` property's enum, default first marked by
/// the schema's `default`.
fn with_profile_enum(tool: &mut Tool, profiles: &crate::semantic::profiles::Profiles) {
    let Some(retrieval) = &profiles.retrieval else {
        return;
    };
    let mut schema = (*tool.input_schema).clone();
    if let Some(profile) = schema
        .get_mut("properties")
        .and_then(|properties| properties.get_mut("profile"))
        .and_then(|value| value.as_object_mut())
    {
        profile.insert("enum".into(), serde_json::json!(retrieval.profiles.keys().collect::<Vec<_>>()));
        profile.insert("default".into(), serde_json::json!(retrieval.default));
    }
    tool.input_schema = Arc::new(schema);
}

/// Tools come from the router; resources and instructions from [`resources`].
#[tool_handler]
impl ServerHandler for ZoteroLibraryTools {
    fn get_info(&self) -> ServerConfig {
        resources::server_info(self.semantic.as_ref().ok().map(|searcher| searcher.profiles()))
    }

    /// The router's tools, with the configured profile names as the `profile` enum of
    /// `zotero_semantic_search`.
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        rmcp::handler::server::common::reject_cursor(request.as_ref())?;
        let supports_cache_hints =
            context.protocol_version().is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);
        let mut tools = Self::tool_router().list_all();
        if let Ok(searcher) = &self.semantic {
            for tool in &mut tools {
                if tool.name == "zotero_semantic_search" {
                    with_profile_enum(tool, searcher.profiles());
                }
            }
        }
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools,
            meta: None,
            next_cursor: None,
            ttl_ms: supports_cache_hints.then_some(0),
            cache_scope: supports_cache_hints.then_some(CacheScope::Public),
        })
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        Ok(resources::list())
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(resources::templates())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        self.read_resource_uri(&request.uri).await.map(Into::into)
    }
}

// =========================================================================
// Helpers
// =========================================================================

/// Wraps a result into a successful [`CallToolResult`] with a text mirror of
/// `summary` followed by the payload as a JSON content block.
fn success(summary: &str, result: &impl serde::Serialize) -> CallToolResult {
    match ContentBlock::json(result) {
        Ok(content) => CallToolResult::success(vec![ContentBlock::text(summary), content]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize response: {e}"))]),
    }
}

/// Builds the pagination metadata for a page of `returned` results: decodes the
/// request cursor (invalid cursors are MCP invalid-params errors, never page 0)
/// and computes the next cursor from the page limit (default 50).
fn page_info(page: Option<&Page>, total_results: Option<u64>, returned: usize) -> Result<PageInfo, McpError> {
    let limit = page.and_then(Page::limit).unwrap_or(50);
    let current_offset = crate::zotero::decode_cursor(page.and_then(Page::cursor))
        .map_err(|e| McpError::invalid_params(format!("invalid cursor: {e}"), None))?;
    Ok(PageInfo {
        returned,
        next_cursor: compute_next_cursor(total_results, returned, limit, current_offset),
    })
}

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
/// Collects partial failures and determines the highest new version for the
/// context.
fn build_write_envelope(
    server: &ZoteroLibraryTools,
    selected: &crate::zotero::driver::SelectedWriteService<'_>,
    outcomes: &[WriteOutcome],
    options: &WriteOptions,
    tool_name: &str,
) -> WriteResultEnvelope {
    let mut partial_failures = Vec::new();
    let mut latest_version: Option<i64> = None;
    let (mut success_count, mut conflict_count, mut error_count) = (0, 0, 0);

    for outcome in outcomes {
        latest_version = latest_version.max(outcome.new_version);
        match (&outcome.status, &outcome.error_message, &outcome.conflict) {
            (WriteOutcomeStatus::Success, ..) => success_count += 1,
            (WriteOutcomeStatus::Conflict, _, conflict) => {
                conflict_count += 1;
                if let Some(conf) = conflict {
                    partial_failures.push(PartialFailure {
                        target: outcome.target_key.clone().unwrap_or_default(),
                        message: conf.message.clone(),
                        retryable: conf.retryable,
                    });
                }
            }
            (WriteOutcomeStatus::Error, message, _) => {
                error_count += 1;
                if let Some(msg) = message {
                    partial_failures.push(PartialFailure {
                        target: outcome.target_key.clone().unwrap_or_default(),
                        message: msg.clone(),
                        // The client already retried what is safe to retry; a surfaced error is final.
                        retryable: false,
                    });
                }
            }
        }
    }

    let mut warnings = if options.dry_run {
        vec!["dry_run mode — operations were validated but not executed".to_string()]
    } else {
        Vec::new()
    };
    warnings.extend(selected.note().map(str::to_owned));

    let summary = if options.dry_run {
        format!("Dry run: {success_count} of {} {tool_name} operation(s) would succeed", outcomes.len())
    } else {
        format!(
            "{success_count} succeeded, {conflict_count} conflicted, {error_count} failed of {} {tool_name} operation(s)",
            outcomes.len()
        )
    };

    WriteResultEnvelope {
        envelope: Envelope {
            warnings,
            partial_failures,
            ..Envelope::new(summary, server.library_context(selected.source_label(), latest_version))
        },
        results: outcomes.to_vec(),
    }
}

/// Most identifiers or items per translation tool call.
const MAX_TRANSLATION_TARGETS: usize = 100;

fn check_count(field: &str, count: usize) -> Result<(), McpError> {
    if (1..=MAX_TRANSLATION_TARGETS).contains(&count) {
        Ok(())
    } else {
        Err(McpError::invalid_params(format!("{field} must hold 1 to {MAX_TRANSLATION_TARGETS} entries"), None))
    }
}

/// A status's wire name (`would_fill`).
fn status_name(status: &impl serde::Serialize) -> String {
    serde_json::to_value(status).ok().and_then(|value| value.as_str().map(str::to_owned)).unwrap_or_default()
}

/// `2 found, 1 duplicate`, in first-seen order.
fn status_counts(statuses: impl Iterator<Item = String>) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for status in statuses {
        match counts.iter_mut().find(|(name, _)| *name == status) {
            Some((_, count)) => *count += 1,
            None => counts.push((status, 1)),
        }
    }
    counts.iter().map(|(name, count)| format!("{count} {name}")).collect::<Vec<_>>().join(", ")
}

/// `; PDFs: 1 would_attach, 2 none_found`, or nothing without PDF results.
fn pdf_counts<'a>(pdfs: impl Iterator<Item = &'a operation::PdfReport>) -> String {
    let counts = status_counts(pdfs.map(|pdf| status_name(&pdf.status)));
    if counts.is_empty() {
        String::new()
    } else {
        format!("; PDFs: {counts}")
    }
}

fn map_operation_error(error: OperationError) -> McpError {
    match error {
        OperationError::Selection(error) => McpError::invalid_params(error.to_string(), None),
        error => McpError::internal_error(error.to_string(), None),
    }
}

/// Returns `true` when a read error is the documented Zotero "no full-text
/// content" response (`404 Not Found` from `GET /items/{key}/fulltext`).
///
/// This is a normal, expected state (a PDF that has not been OCR'd/indexed),
/// not a transport or configuration failure — callers route it to a graceful
/// result rather than a hard error.
fn is_no_fulltext(e: &ReadError) -> bool {
    matches!(
        &e.0,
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
        &e.0,
        ZoteroApiError::Config(msg)
            if msg.starts_with("No attachments found for parent item")
                || msg.starts_with("No attachment found for parent item")
                || msg.starts_with("No PDF attachment found for parent item")
    )
}

/// Maps a [`ReadError`] to an MCP error response.
pub(super) fn map_read_error(e: ReadError) -> McpError {
    let message = format!("{e}");
    match &e.0 {
        ZoteroApiError::Config(_) => McpError::invalid_params(message, None),
        ZoteroApiError::Api {
            status,
            ..
        } if *status == 404 => McpError::resource_not_found(message, None),
        _ => McpError::internal_error(message, None),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    /// Locks the versioned contract of each MCP tool the server exposes.
    ///
    /// The `#[tool_router]` macro compiles the static tool metadata (names,
    /// descriptions, parameter JSON schemas) at build time, so this test needs
    /// no server instance, env vars, or network — mirroring `examples/list_tools.rs`.
    ///
    /// Every tool in the router is snapshotted under its own name with `insta`, so
    /// a contract change (a renamed/added/removed tool, an altered description, a
    /// shifted parameter schema) fails here and is deliberately reviewed via
    /// `cargo insta review`. The expected tool count makes adding or removing a
    /// tool a deliberate act.
    ///
    /// See ARCHITECTURE.md §V1 MCP Tool Catalog for the intended tool set.
    #[test]
    fn mcp_tool_surface_snapshot() {
        let tools = LaboroServer::tool_router().list_all();
        assert_eq!(tools.len(), 12, "tool set changed: add/remove snapshots deliberately");
        for tool in &tools {
            // The user chooses the write backend (`laboro mcp --write-backend`, `[zotero].write_backend`);
            // no tool lets the model choose it.
            let schema = serde_json::to_string(&tool.input_schema).expect("schema serializes");
            assert!(!schema.contains("backend"), "{} takes a backend parameter", tool.name);
            let definition = serde_json::to_string_pretty(tool).expect("tool definition serializes");
            insta::assert_snapshot!(format!("mcp_tool_surface_snapshot__{}", tool.name), definition);
        }
    }

    use super::*;
    use crate::zotero::client::no_throttle_no_backoff_policies;
    use crate::zotero::driver::{TransportEnablement, WriteBackend};
    use crate::zotero::generated::zotero_web::types;
    use crate::zotero::transport::LAST_MODIFIED_VERSION_HEADER;

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    fn config_at_urls(local_url: &str, web_url: &str, api_key: Option<&str>) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: local_url.parse().expect("valid base URL"),
            web_base_url: web_url.parse().expect("valid base URL"),
            api_key: api_key.map(str::to_owned),
            library: crate::zotero::indexing_source::LibraryIdentity::new(
                crate::zotero::indexing_source::LibraryType::Users,
                0,
            ),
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

    fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
        crate::zotero::test_fixtures::item(key, version, item_type, title)
    }

    fn structured_json(result: &CallToolResult) -> serde_json::Value {
        match &result.content[1] {
            ContentBlock::Text(tc) => serde_json::from_str(&tc.text).expect("structured content must be valid JSON"),
            other => panic!("expected JSON text content block, got {other:?}"),
        }
    }

    // --- validate_set_vs_incremental ---

    #[test]
    fn semantic_search_params_validate_query_and_limit() {
        use serde_json::json;
        let parse = |value: serde_json::Value| serde_json::from_value::<SemanticSearchParams>(value).expect("params");
        let ok = parse(json!({"query": "  attention  "}));
        assert_eq!(ok.limit, 10, "default limit");
        assert_eq!(ok.validated_query(), Ok("attention"));
        assert!(parse(json!({"query": "   "})).validated_query().is_err());
        assert!(parse(json!({"query": "q", "limit": 0})).validated_query().is_err());
        assert!(parse(json!({"query": "q", "limit": 51})).validated_query().is_err());
        assert!(parse(json!({"query": "q", "limit": 50})).validated_query().is_ok());
        assert!(parse(json!({"query": "q", "limit": 1})).validated_query().is_ok());
        assert!(serde_json::from_value::<SemanticSearchParams>(json!({"limit": 5})).is_err(), "query is required");
        assert!(serde_json::from_value::<SemanticSearchParams>(json!({"query": "q", "bogus": 1})).is_err());
    }

    #[test]
    fn validate_set_vs_incremental_rules() {
        use ItemOperation::{CreateItem, UpdateCollections, UpdateTags};

        fn update_tags(add: Option<Vec<&str>>, remove: Option<Vec<&str>>, set: Option<Vec<&str>>) -> ItemOperation {
            UpdateTags {
                item_key: "KEY".into(),
                expected_version: 1,
                add: add.map(|v| v.into_iter().map(str::to_owned).collect()),
                remove: remove.map(|v| v.into_iter().map(str::to_owned).collect()),
                set: set.map(|v| v.into_iter().map(str::to_owned).collect()),
            }
        }

        // Setting is mutually exclusive with incremental add/remove.
        assert!(validate_set_vs_incremental(&update_tags(Some(vec!["t1"]), None, None)).is_ok());
        assert!(validate_set_vs_incremental(&update_tags(None, Some(vec!["t1"]), None)).is_ok());
        assert!(validate_set_vs_incremental(&update_tags(None, None, Some(vec!["t2"]))).is_ok());
        assert!(validate_set_vs_incremental(&update_tags(Some(vec!["t1"]), None, Some(vec!["t2"]))).is_err());
        assert!(validate_set_vs_incremental(&update_tags(None, Some(vec!["t1"]), Some(vec!["t2"]))).is_err());

        // The same rule holds for the collections operation.
        let collections = UpdateCollections {
            item_key: "KEY".into(),
            expected_version: 1,
            add: Some(vec!["COLL1".into()]),
            remove: None,
            set: Some(vec!["COLL2".into()]),
        };
        assert!(validate_set_vs_incremental(&collections).is_err());

        // Non-update operations carry no set/add/remove fields and always pass.
        let create = CreateItem {
            item: serde_json::json!({"itemType": "book"}),
        };
        assert!(validate_set_vs_incremental(&create).is_ok());
    }

    // --- WriteOptions defaults ---

    #[test]
    fn write_options_defaults_and_deserialization() {
        // Defaults: no dry-run, not atomic, no library-version precondition.
        let defaults = WriteOptions::default();
        assert!(!defaults.dry_run);
        assert!(!defaults.atomic);
        assert!(defaults.expected_library_version.is_none());

        // All fields deserialize from JSON.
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

    // --- WriteResultEnvelope wire shape ---

    #[test]
    fn write_result_envelope_serializes_flattened_outcomes() {
        let envelope = WriteResultEnvelope {
            envelope: Envelope::new("1 succeeded", test_context("web-api")),
            results: vec![WriteOutcome::success("create_item", Some("KEY".into()), Some(42))],
        };
        let json: serde_json::Value = serde_json::to_value(&envelope).expect("should serialize");
        assert_eq!(json["summary"], "1 succeeded");
        assert_eq!(json["context"]["source"], "web-api");
        assert_eq!(json["context"]["library_version"], 42);
        assert!(json["warnings"].as_array().expect("warnings").is_empty());
        assert!(json["partial_failures"].as_array().expect("partial_failures").is_empty());
        assert_eq!(
            json["results"][0],
            serde_json::json!({
                "op": "create_item",
                "status": "success",
                "target_key": "KEY",
                "new_version": 42,
                "conflict": null,
            })
        );
    }

    // ===================================================================
    // Task 4.1: MCP server struct has separate read and write service fields
    // ===================================================================
    // These tests access private fields — they must live in this module.

    fn test_config() -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: "http://localhost:23119/api/".parse().expect("valid base URL"),
            web_base_url: "https://api.zotero.org".parse().expect("valid base URL"),
            api_key: Some("test-key".into()),
            library: crate::zotero::indexing_source::LibraryIdentity::new(
                crate::zotero::indexing_source::LibraryType::Users,
                0,
            ),
        }
    }

    #[tokio::test]
    async fn mcp_server_connects_without_an_api_key() {
        let mut config = test_config();
        config.api_key = None;
        LaboroServer::connect(&config).await.expect("connect should succeed even without API key");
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
        let server = LaboroServer::connect(&test_config()).await.expect("configure should succeed");
        let ctx = server.library_context("local-api", Some(42));
        assert_eq!(ctx.source, "local-api");
        assert_eq!(ctx.library.library_type, "users");
        assert_eq!(ctx.library.id, "0");
        assert_eq!(ctx.library_version, Some(42));
    }

    #[tokio::test]
    async fn library_context_for_writes_sets_web_api_source() {
        let server = LaboroServer::connect(&test_config()).await.expect("configure should succeed");
        let ctx = server.library_context("web-api", Some(99));
        assert_eq!(ctx.source, "web-api");
        assert_eq!(ctx.library.library_type, "users");
        assert_eq!(ctx.library.id, "0");
        assert_eq!(ctx.library_version, Some(99));
    }

    #[tokio::test]
    async fn library_context_supports_missing_version() {
        let server = LaboroServer::connect(&test_config()).await.expect("configure should succeed");
        let ctx = server.library_context("local-api", None);
        assert!(ctx.library_version.is_none(), "library_version should be None when not provided");
    }

    // ===================================================================
    // build_write_envelope reports the selected write backend
    // ===================================================================
    // This exercises the actual envelope builder used by all write handlers.

    /// A server over a mocked web API only (no local transport).
    async fn web_only_server(web: &httpmock::MockServer) -> LaboroServer {
        mock_remote_auth_ok(web, "test-key");
        mock_remote_versions_ok(web, "test-key");
        LaboroServer::connect_with_policies(
            &config_at_urls(&web.base_url(), &web.base_url(), Some("test-key")),
            TransportEnablement {
                local: false,
                remote: true,
            },
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure should succeed")
    }

    #[tokio::test]
    async fn build_write_envelope_sets_the_selected_source() {
        let web = httpmock::MockServer::start();
        let server = web_only_server(&web).await;
        let selected = server.driver.dry_run_write_service().expect("web writes");
        let envelope = build_write_envelope(&server, &selected, &[], &WriteOptions::default(), "items");
        assert_eq!(envelope.envelope.context.source, "web-api", "without a local API writes go to the web API");
    }

    #[tokio::test]
    async fn build_write_envelope_with_empty_outcomes_has_zero_results() {
        let web = httpmock::MockServer::start();
        let server = web_only_server(&web).await;
        let selected = server.driver.dry_run_write_service().expect("web writes");
        let envelope = build_write_envelope(&server, &selected, &[], &WriteOptions::default(), "items");
        assert!(envelope.results.is_empty());
        assert!(envelope.envelope.partial_failures.is_empty());
        assert!(!envelope.envelope.summary.is_empty(), "summary must be non-empty even with zero operations");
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
    fn success_mirrors_summary_and_flattens_envelope_fields() {
        let result = SearchItemsResult {
            envelope: Envelope::new("Found 3 items", test_context("local-api")),
            items: vec![],
            page: None,
        };
        let tool_result = success(&result.envelope.summary, &result);
        assert_eq!(tool_result.content.len(), 2, "result must have exactly text + JSON");
        match &tool_result.content[0] {
            ContentBlock::Text(tc) => assert_eq!(tc.text, "Found 3 items", "text mirror must equal summary"),
            other => panic!("expected Text content block, got {other:?}"),
        }
        let json = structured_json(&tool_result);
        for field in ["summary", "context", "items", "warnings", "partial_failures"] {
            assert!(json.get(field).is_some(), "JSON must have '{field}'");
        }
        assert!(json.get("page").is_none(), "absent page must be omitted");
        assert!(json["context"].get("library").is_some() && json["context"].get("source").is_some());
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
            envelope: Envelope::new("test", test_context("local-api")),
            items: vec![],
            page: None,
        };
        let json = serde_json::to_string(&result).expect("should serialize");
        assert!(!json.contains("qdrant"), "search result must not reference Qdrant");
        assert!(!json.contains("embedding"), "search result must not reference embeddings");
        assert!(!json.contains("vector"), "search result must not reference vectors");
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
            then.ok(&items.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11");
        });

        let collections = vec![types::Collection {
            data: types::CollectionData {
                key: Some("COLL1234".into()),
                name: "Router Collection".into(),
                version: Some(4),
                ..Default::default()
            },
            key: "COLL1234".into(),
            version: 4,
            ..Default::default()
        }];
        let collections_mock = mock_server.list_collections(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
            then.ok(&collections.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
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
        let server = LaboroServer::connect_with_policies(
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

        let server = LaboroServer::connect_with_policies(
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

        let server = LaboroServer::connect_with_policies(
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

        let server = LaboroServer::connect_with_policies(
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
            then.ok(&empty.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "21");
        });

        let local_router = LaboroServer::connect_with_policies(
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
            then.ok(&empty.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "31");
        });

        let remote_router = LaboroServer::connect_with_policies(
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
        let router = LaboroServer::connect_with_policies(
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
            then.ok(&empty.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "40");
        });

        let router = LaboroServer::connect_with_policies(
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

    // --- resources and instructions ---

    use crate::semantic::cache::{CacheKey, MineruCache, test_zip};
    use crate::semantic::mineru::{MineruConfig, MineruOcrMode, MineruTier};
    use crate::zotero::item_schema::FIXTURE_SCHEMA;

    const STRUCTURED: &[u8] = include_bytes!("../../semantic/mineru/fixtures/structured_content.json");
    const ATTACH_MD5: &str = "A1B2C3D4E5F60718293A4B5C6D7E8F90";

    fn mineru_config() -> MineruConfig {
        MineruConfig {
            url: "http://127.0.0.1:8000".parse().expect("url"),
            api_key_env: None,
            tier: MineruTier::Flash,
            ocr_mode: MineruOcrMode::Auto,
            timeout: std::time::Duration::from_secs(1),
            poll_interval: std::time::Duration::from_millis(10),
            concurrency: 2,
        }
    }

    /// A local-only server over `mock`, with content resources over `cache_dir`.
    async fn resource_server(mock: &httpmock::MockServer, cache_dir: &std::path::Path) -> LaboroServer {
        mock_local_versions_ok(mock);
        let enablement = TransportEnablement {
            local: true,
            remote: false,
        };
        LaboroServer::connect_with_policies(
            &config_at_urls(&mock.base_url(), &mock.base_url(), None),
            enablement,
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure")
        .with_documents(resources::DocumentStore::new(
            cache_dir,
            &mineru_config(),
            crate::semantic::mineru::chunker::ChunkingConfig::default(),
        ))
    }

    fn mock_item(mock: &httpmock::MockServer, item: types::Item) {
        let key = item.key.parse().expect("valid key");
        mock.get_item(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.ok(&item).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "5");
        });
    }

    fn attachment(key: &str) -> types::Item {
        let mut item = item(key, 5, "attachment", "Full Text");
        item.data.md5 = Some(ATTACH_MD5.to_owned());
        item
    }

    fn publish_cached(cache_dir: &std::path::Path, attachment_key: &str) {
        let key = CacheKey::derive(attachment_key, Some(&ATTACH_MD5.to_ascii_lowercase()), Some("flash"), "auto");
        let zip = test_zip(&[
            ("markdown.md", b"# A Study of Things\n\nFull text."),
            ("structured_content.json", STRUCTURED),
            ("images/page_2_image_0.jpg", b"jpg"),
        ]);
        MineruCache::new(cache_dir).publish(&key, &zip).expect("publishes");
    }

    fn text_of(result: &ReadResourceResult) -> (&str, Option<&str>) {
        match &result.contents[0] {
            ResourceContents::TextResourceContents {
                text,
                mime_type,
                ..
            } => (text, mime_type.as_deref()),
            other => panic!("expected text contents, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn initialize_result_carries_instructions_and_the_resources_capability() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let info = ServerHandler::get_info(&resource_server(&mock, cache.path()).await);
        let instructions = info.instructions.expect("instructions");
        assert!(instructions.lines().count() <= 25, "instructions stay short");
        for needle in [
            "zotero_semantic_search",
            "zotero_get_items",
            "item_key",
            "laboro://docs/semantic/point-schema",
            "laboro://docs/semantic/filtering",
            "laboro://docs/zotero/item-types",
        ] {
            assert!(instructions.contains(needle), "{needle}");
        }
        assert!(info.capabilities.resources.is_some() && info.capabilities.tools.is_some());
    }

    #[test]
    fn instructions_list_every_profile_and_the_default() {
        let profiles = crate::config::sample_profiles();
        let instructions = resources::instructions(Some(&profiles));
        assert!(instructions.lines().count() <= 25, "instructions stay short:\n{instructions}");
        assert!(instructions.contains("laboro://docs/semantic/retrieval-profiles"));
        let retrieval = profiles.retrieval.as_ref().expect("the sample has profiles");
        for name in retrieval.profiles.keys() {
            assert!(instructions.contains(&format!("  - `{name}`")), "{name}: {instructions}");
        }
        assert!(instructions.contains(&format!("  - `{}` (default): ", retrieval.default)), "{instructions}");
        assert!(resources::instructions(None).contains("not configured"));
    }

    #[test]
    fn profile_input_enumerates_the_configured_profiles() {
        let profiles = crate::config::sample_profiles();
        let mut tool = ZoteroLibraryTools::tool_router()
            .list_all()
            .into_iter()
            .find(|tool| tool.name == "zotero_semantic_search")
            .expect("the search tool");
        with_profile_enum(&mut tool, &profiles);
        let profile = &tool.input_schema["properties"]["profile"];
        assert_eq!(profile["enum"], serde_json::json!(["hybrid", "notation", "papers"]));
        assert_eq!(profile["default"], "hybrid");
    }

    #[test]
    fn resources_and_templates_are_listed() {
        let uris: Vec<_> = resources::list().resources.into_iter().map(|resource| resource.uri).collect();
        assert_eq!(
            uris,
            [
                "laboro://docs/semantic/retrieval-profiles",
                "laboro://docs/semantic/point-schema",
                "laboro://docs/semantic/filtering",
                "laboro://docs/zotero/item-types"
            ]
        );
        let templates: Vec<_> =
            resources::templates().resource_templates.into_iter().map(|template| template.uri_template).collect();
        assert_eq!(
            templates,
            [
                "laboro://docs/zotero/item-types/{item_type}/fields",
                "laboro://items/{item_key}/abstract",
                "laboro://attachments/{attachment_key}/document",
                "laboro://attachments/{attachment_key}/pages/{page}",
                "laboro://attachments/{attachment_key}/images/{image_name}",
            ]
        );
    }

    #[tokio::test]
    async fn documentation_resources_are_markdown_and_unknown_uris_are_not_found() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        for (uri, needle) in [
            ("laboro://docs/semantic/point-schema", "## `zotero.parent_item`"),
            ("laboro://docs/semantic/filtering", "## Pitfalls"),
        ] {
            let result = server.read_resource_uri(uri).await.expect("reads");
            let (text, mime) = text_of(&result);
            assert_eq!(mime, Some("text/markdown"));
            assert!(text.contains(needle), "{uri}");
        }
        for uri in ["laboro://nope", "laboro://docs/semantic/other", "laboro://attachments/A/unknown"] {
            let error = server.read_resource_uri(uri).await.expect_err(uri);
            assert_eq!(error.code, ErrorCode::RESOURCE_NOT_FOUND, "{uri}");
        }
    }

    #[tokio::test]
    async fn item_type_resources_read_the_schema_once_and_report_unknown_types() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        let schema = mock.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/schema");
            then.status(200).header("content-type", "application/json").body(FIXTURE_SCHEMA);
        });
        let list = server.read_resource_uri("laboro://docs/zotero/item-types").await.expect("list");
        assert!(text_of(&list).0.contains("| `journalArticle` | Journal Article |"));
        let fields =
            server.read_resource_uri("laboro://docs/zotero/item-types/conferencePaper/fields").await.expect("fields");
        let (text, mime) = text_of(&fields);
        assert_eq!(mime, Some("text/markdown"));
        assert!(text.contains("| `proceedingsTitle` | Proceedings Title | `publicationTitle` |"));
        assert_eq!(schema.calls(), 1, "the schema is fetched once per process");

        let error =
            server.read_resource_uri("laboro://docs/zotero/item-types/bogus/fields").await.expect_err("unknown type");
        assert_eq!(error.code, ErrorCode::RESOURCE_NOT_FOUND);
        assert!(error.message.contains("laboro://docs/zotero/item-types"));
    }

    #[tokio::test]
    async fn schema_fetch_failure_is_an_error_not_a_panic() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/schema");
            then.status(500);
        });
        let error = server.read_resource_uri("laboro://docs/zotero/item-types").await.expect_err("fails");
        assert_eq!(error.code, ErrorCode::INTERNAL_ERROR);
    }

    #[tokio::test]
    async fn abstract_resource_reads_abstract_note_and_rejects_empty() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        let mut with = item("ABCD2345", 1, "book", "Has abstract");
        with.data.abstract_note = Some("We study things.".to_owned());
        mock_item(&mock, with);
        mock_item(&mock, item("EFGH6789", 1, "book", "No abstract"));

        let result = server.read_resource_uri("laboro://items/ABCD2345/abstract").await.expect("reads");
        assert_eq!(text_of(&result), ("We study things.", Some("text/plain")));
        let error = server.read_resource_uri("laboro://items/EFGH6789/abstract").await.expect_err("empty");
        assert_eq!(error.code, ErrorCode::RESOURCE_NOT_FOUND);
    }

    #[tokio::test]
    async fn document_page_and_image_resources_are_read_from_the_cache() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHAB"));
        publish_cached(cache.path(), "ATTACHAB");

        let document = server.read_resource_uri("laboro://attachments/ATTACHAB/document").await.expect("document");
        assert_eq!(text_of(&document), ("# A Study of Things\n\nFull text.", Some("text/markdown")));

        let page = server.read_resource_uri("laboro://attachments/ATTACHAB/pages/1").await.expect("page");
        let (text, mime) = text_of(&page);
        assert_eq!(mime, Some("text/markdown"));
        assert!(text.starts_with("# A Study of Things\n\n"), "{text}");
        assert!(text.contains("\n\n## 1 Introduction\n\n"), "{text}");
        assert!(!text.contains("Journal of Examples"), "page furniture is skipped");

        let image =
            server.read_resource_uri("laboro://attachments/ATTACHAB/images/page_2_image_0.jpg").await.expect("image");
        match &image.contents[0] {
            ResourceContents::BlobResourceContents {
                blob,
                mime_type,
                uri,
                ..
            } => {
                assert_eq!(blob, "anBn", "base64 of the entry bytes");
                assert_eq!(mime_type.as_deref(), Some("image/jpeg"));
                assert_eq!(uri, "laboro://attachments/ATTACHAB/images/page_2_image_0.jpg");
            }
            other => panic!("expected blob contents, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn page_and_image_errors_are_precise() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHAB"));
        publish_cached(cache.path(), "ATTACHAB");
        let code = |uri: &'static str| {
            let server = &server;
            async move { server.read_resource_uri(uri).await.expect_err(uri).code }
        };
        assert_eq!(code("laboro://attachments/ATTACHAB/pages/0").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/pages/x").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/pages/99").await, ErrorCode::RESOURCE_NOT_FOUND);
        for traversal in [
            "laboro://attachments/ATTACHAB/images/../structured_content.json",
            "laboro://attachments/ATTACHAB/images/..%2Fx.png",
            "laboro://attachments/ATTACHAB/images/a/b.png",
            "laboro://attachments/ATTACHAB/images/a\\b.png",
            "laboro://attachments/ATTACHAB/images/x..png",
        ] {
            let error = server.read_resource_uri(traversal).await;
            // `..%2Fx.png` has no separator and passes the syntax check; the entry does not exist.
            let error = error.expect_err(traversal);
            assert!(
                matches!(error.code, ErrorCode::INVALID_PARAMS | ErrorCode::RESOURCE_NOT_FOUND),
                "{traversal}: {error:?}"
            );
        }
        assert_eq!(code("laboro://attachments/ATTACHAB/images/../x.png").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/x..png").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/a.svg").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/none.png").await, ErrorCode::RESOURCE_NOT_FOUND);
    }

    #[tokio::test]
    async fn cache_miss_never_extracts_and_suggests_index_sync() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHCD"));
        mock_item(&mock, item("PARENTAB", 1, "book", "Not an attachment"));
        let error = server.read_resource_uri("laboro://attachments/ATTACHCD/pages/1").await.expect_err("miss");
        assert_eq!(error.code, ErrorCode::RESOURCE_NOT_FOUND);
        assert!(error.message.contains("laboro index sync --item ATTACHCD"), "{}", error.message);
        assert!(!cache.path().join("mineru").exists(), "reading never writes the cache");

        let error =
            server.read_resource_uri("laboro://attachments/PARENTAB/document").await.expect_err("not attachment");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn content_resources_need_a_configured_cache() {
        let mock = httpmock::MockServer::start();
        mock_local_versions_ok(&mock);
        let enablement = TransportEnablement {
            local: true,
            remote: false,
        };
        let server = LaboroServer::connect_with_policies(
            &config_at_urls(&mock.base_url(), &mock.base_url(), None),
            enablement,
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure");
        let error = server.read_resource_uri("laboro://attachments/ATTACHAB/document").await.expect_err("unconfigured");
        assert_eq!(error.code, ErrorCode::INTERNAL_ERROR);
    }

    // --- Metadata translation tools ---

    mod translation {
        use std::path::Path;

        use serde_json::{Value, json};

        use super::*;
        use crate::zotero::translation::TranslatorConfig;
        use crate::zotero::translation::cache::TranslationCache;
        use crate::zotero::translation::convert::tests::{SCHEMA, fixture};

        const API_KEY: &str = "test-key";

        /// A server over one mock Zotero (local and web), a mock translator and a cache directory.
        async fn translation_server(
            zotero: &httpmock::MockServer,
            translator: &httpmock::MockServer,
            cache: &Path,
        ) -> LaboroServer {
            mock_local_versions_ok(zotero);
            mock_remote_auth_ok(zotero, API_KEY);
            mock_remote_versions_ok(zotero, API_KEY);
            zotero.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/schema");
                then.status(200).header("content-type", "application/json").body(SCHEMA);
            });
            let client = TranslatorClient::new(&TranslatorConfig {
                base_url: translator.base_url().parse().expect("URL"),
                timeout: std::time::Duration::from_secs(5),
                concurrency: 2,
            })
            .expect("client")
            .with_cache(TranslationCache::new(cache))
            .with_pdf_resolver(translator.url("/oa/search").parse().expect("URL"));
            LaboroServer::connect_with_policies(
                &config_at_urls(&zotero.base_url(), &zotero.base_url(), Some(API_KEY)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure")
            .with_translator(Ok(client))
        }

        fn translates<'a>(
            translator: &'a httpmock::MockServer,
            identifier: &str,
            fixture_name: &str,
        ) -> httpmock::Mock<'a> {
            let body = serde_json::to_string(&fixture(fixture_name)).expect("serialises");
            translator.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/search").body(identifier);
                then.status(200).header("content-type", "application/json").body(body);
            })
        }

        fn library_search<'a>(zotero: &'a httpmock::MockServer, items: Vec<types::Item>) -> httpmock::Mock<'a> {
            zotero.list_items(|when, then| {
                when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
                then.ok(&items.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "20");
            })
        }

        fn library_item(data: Value) -> types::Item {
            let key = data["key"].clone();
            let version = data["version"].clone();
            serde_json::from_value(json!({"key": key, "version": version, "data": data})).expect("item")
        }

        /// Cached answers (translations and open-access lookups).
        fn cached_entries(cache: &Path) -> usize {
            std::fs::read_dir(cache.join("translator")).map_or(0, |entries| entries.count())
        }

        fn lookup(identifiers: &[&str], add: bool) -> Parameters<LookupIdentifierParams> {
            Parameters(LookupIdentifierParams {
                identifiers: identifiers.iter().map(|id| (*id).to_owned()).collect(),
                add,
                allow_duplicate: false,
                collections: vec!["COLL1234".into()],
                tags: vec!["to-read".into()],
                refresh: false,
            })
        }

        fn enrich(key: &str, apply: bool) -> Parameters<EnrichItemsParams> {
            Parameters(EnrichItemsParams {
                items: vec![EnrichItemTarget {
                    key: Some(key.into()),
                    identifier: None,
                }],
                apply,
                refresh: false,
            })
        }

        #[tokio::test]
        async fn a_preview_then_add_asks_the_translator_once_and_consumes_the_cache() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            let doi = translates(&translator, "10.2307/4486062", "doi");
            library_search(&zotero, Vec::new());
            let create = zotero.create_items(|when, then| {
                when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key(API_KEY);
                let mut response = types::MultiWriteResponse::default();
                response.success.insert("0".into(), "NEWITEM1".into());
                then.ok(&response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "21");
            });

            let preview = structured_json(
                &server
                    .zotero_lookup_identifier(lookup(&["https://doi.org/10.2307/4486062", "nonsense"], false))
                    .await
                    .expect("preview"),
            );
            assert_eq!(preview["results"][0]["status"], "found");
            assert_eq!(preview["results"][0]["normalized"], "doi:10.2307/4486062");
            assert_eq!(preview["results"][0]["item"]["collections"], json!(["COLL1234"]));
            assert_eq!(preview["results"][1]["status"], "invalid");
            assert_eq!(preview["partial_failures"][0]["target"], "nonsense");
            assert!(preview["warnings"][0].as_str().expect("hint").contains("add: true"));
            assert_eq!(preview["context"]["source"], "local-api");
            assert_eq!(create.calls(), 0, "a preview writes nothing");
            assert_eq!(cached_entries(cache.path()), 1);

            let added = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect("add"),
            );
            assert_eq!(added["results"][0]["status"], "added");
            assert_eq!(added["results"][0]["key"], "NEWITEM1");
            assert_eq!(added["context"]["source"], "web-api");
            assert_eq!(added["context"]["library_version"], 21);
            assert_eq!(create.calls(), 1);
            assert_eq!(doi.calls(), 1, "the add used the cached translation");
            assert_eq!(cached_entries(cache.path()), 0, "a successful write consumes the entry");
        }

        #[tokio::test]
        async fn a_duplicate_is_reported_and_not_created() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            translates(&translator, "10.2307/4486062", "doi");
            library_search(
                &zotero,
                vec![library_item(json!({"key": "HAVE1234", "version": 3, "itemType": "journalArticle",
                                         "title": "Other", "DOI": "10.2307/4486062"}))],
            );
            let create = zotero.create_items(|when, then| {
                when.library_type(types::LibraryType::Users).library_id(0);
                then.ok(&types::MultiWriteResponse::default());
            });
            let result = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect("add"),
            );
            assert_eq!(result["results"][0]["status"], "duplicate");
            assert_eq!(result["results"][0]["key"], "HAVE1234");
            assert_eq!(create.calls(), 0);
            assert_eq!(cached_entries(cache.path()), 1, "a duplicate keeps the entry");
        }

        fn thin_article(zotero: &httpmock::MockServer) {
            let item = library_item(json!({"key": "ABCD2345", "version": 7, "itemType": "journalArticle",
                                           "title": "Can History Be Open Source? Wikipedia and the Future of the Past",
                                           "DOI": "10.2307/4486062", "date": "2006",
                                           "creators": [{"creatorType": "author", "firstName": "R.", "lastName": "Rosenzweig"}]}));
            zotero.get_item(|when, then| {
                when.library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key(&"ABCD2345".parse().expect("valid key"))
                    .zotero_api_version(3);
                then.ok(&item).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "7");
            });
        }

        #[tokio::test]
        async fn enrichment_previews_then_fills_with_the_items_version() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            let doi = translates(&translator, "10.2307/4486062", "doi");
            thin_article(&zotero);
            let patch = zotero.patch_item(|when, then| {
                when.item_key(&"ABCD2345".parse().expect("valid key"))
                    .if_unmodified_since_version(7)
                    .zotero_api_key(API_KEY);
                then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "8");
            });

            let preview =
                structured_json(&server.zotero_enrich_items(enrich("ABCD2345", false)).await.expect("preview"));
            let result = &preview["results"][0];
            assert_eq!(result["status"], "would_fill");
            assert_eq!(result["filled"]["pages"], "117-146");
            assert!(result["filled"].get("date").is_none());
            assert_eq!(result["conflicts"][0]["field"], "date");
            assert_eq!(result["conflicts"][0]["current"], "2006");
            assert!(result.get("version").is_none(), "no version before a write");
            assert_eq!(patch.calls(), 0);

            let applied = structured_json(&server.zotero_enrich_items(enrich("ABCD2345", true)).await.expect("apply"));
            assert_eq!(applied["results"][0]["status"], "filled");
            assert_eq!(applied["results"][0]["version"], 8);
            assert_eq!(patch.calls(), 1);
            assert_eq!(doi.calls(), 1);
            assert_eq!(cached_entries(cache.path()), 0);
        }

        #[tokio::test]
        async fn a_changed_item_is_a_conflict_and_keeps_the_cache_for_the_retry() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            translates(&translator, "10.2307/4486062", "doi");
            thin_article(&zotero);
            zotero.patch_item(|when, then| {
                when.item_key(&"ABCD2345".parse().expect("valid key"));
                then.into_inner().status(412).header(LAST_MODIFIED_VERSION_HEADER, "9");
            });
            let applied = structured_json(&server.zotero_enrich_items(enrich("ABCD2345", true)).await.expect("apply"));
            assert_eq!(applied["results"][0]["status"], "conflict");
            assert!(applied["results"][0]["message"].as_str().expect("message").contains("now 9"));
            assert_eq!(applied["partial_failures"][0]["retryable"], true);
            assert_eq!(cached_entries(cache.path()), 1, "a failed write keeps the entry");
        }

        /// A server whose local API (`local`, with the schema and an empty library) is separate
        /// from the web API (`web`), with local writes enabled and keys under `cache`.
        async fn local_and_web_server(
            local: &httpmock::MockServer,
            web: &httpmock::MockServer,
            translator: &httpmock::MockServer,
            cache: &Path,
            server_id: Option<&str>,
        ) -> LaboroServer {
            local.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/users/0/items/top");
                let then = then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").json_body(json!([]));
                if let Some(server_id) = server_id {
                    then.header("Zotero-Server-ID", server_id);
                }
            });
            local.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/schema");
                then.status(200).header("content-type", "application/json").body(SCHEMA);
            });
            library_search(local, Vec::new());
            mock_remote_auth_ok(web, API_KEY);
            mock_remote_versions_ok(web, API_KEY);
            let client = TranslatorClient::new(&TranslatorConfig {
                base_url: translator.base_url().parse().expect("URL"),
                timeout: std::time::Duration::from_secs(5),
                concurrency: 2,
            })
            .expect("client")
            .with_cache(TranslationCache::new(cache))
            .with_pdf_resolver(translator.url("/oa/search").parse().expect("URL"));
            LaboroServer::connect_with_policies(
                &config_at_urls(&local.base_url(), &web.base_url(), Some(API_KEY)),
                TransportEnablement::all(),
                &no_throttle_no_backoff_policies(),
            )
            .await
            .expect("configure")
            .with_translator(Ok(client))
            .with_local_writes(crate::zotero::local_write::LocalKeyStore::new(cache), WriteBackend::Auto)
        }

        fn creates<'a>(zotero: &'a httpmock::MockServer, marker: &str, key: &str) -> httpmock::Mock<'a> {
            zotero.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/users/0/items").body_includes(marker);
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "21").json_body(json!({
                    "successful": {}, "success": {"0": key}, "unchanged": {}, "failed": {}
                }));
            })
        }

        #[tokio::test]
        async fn an_added_item_gets_its_open_access_pdf() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            translates(&translator, "10.2307/4486062", "doi");
            library_search(&zotero, Vec::new());
            let pdf_url = translator.url("/paper.pdf");
            let resolver = translator.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/oa/search").json_body(json!({"doi": "10.2307/4486062"}));
                then.status(200).json_body(json!([
                    {"pageURL": "https://example.org/landing", "version": "submittedVersion"},
                    {"url": translator.url("/challenge"), "pageURL": "https://example.org", "version": "publishedVersion"},
                    {"url": pdf_url, "pageURL": "https://example.org", "version": "acceptedVersion"}
                ]));
            });
            translator.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/challenge");
                then.status(200).header("content-type", "text/html").body("<html>Just a moment...</html>");
            });
            let download = translator.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/paper.pdf");
                then.status(200).header("content-type", "application/pdf").body("%PDF-1.4 test");
            });
            let item = creates(&zotero, "\"itemType\":\"journalArticle\"", "NEWITEM1");
            let attachment = creates(&zotero, "\"linkMode\":\"imported_url\"", "ATTACHAB");
            let named = zotero.mock(|when, then| {
                when.method(httpmock::Method::PATCH).path("/users/0/items/ATTACHAB").body_includes("\"filename\":");
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "22");
            });
            let authorize = zotero.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/users/0/items/ATTACHAB/file").body_includes("md5=");
                then.status(200).json_body(json!({"url": zotero.url("/upload"), "contentType": "application/pdf",
                                                  "prefix": "P", "suffix": "S", "uploadKey": "UPKEY"}));
            });
            let upload = zotero.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/upload").body("P%PDF-1.4 testS");
                then.status(201);
            });
            let register = zotero.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/users/0/items/ATTACHAB/file").body_includes("upload=UPKEY");
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "22");
            });

            let preview = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], false)).await.expect("preview"),
            );
            let pdf = &preview["results"][0]["pdf"];
            assert_eq!(pdf["status"], "would_attach");
            assert_eq!(pdf["version"], "published");
            assert_eq!(download.calls(), 0, "a preview downloads nothing");

            let added = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect("add"),
            );
            let result = &added["results"][0];
            assert_eq!(result["status"], "added");
            assert_eq!(result["pdf"]["status"], "attached", "{result}");
            assert_eq!(result["pdf"]["key"], "ATTACHAB");
            assert_eq!(result["pdf"]["version"], "accepted", "the HTML challenge was skipped");
            assert_eq!(resolver.calls(), 1, "the add used the cached open-access lookup");
            for mock in [&item, &attachment, &named, &authorize, &upload, &register, &download] {
                assert_eq!(mock.calls(), 1);
            }
            assert_eq!(cached_entries(cache.path()), 0, "both answers were consumed");
        }

        #[tokio::test]
        async fn local_writes_go_to_the_local_api_with_its_key_and_server_id() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1")).await;
            translates(&translator, "10.2307/4486062", "doi");
            let authorize = local.mock(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/local/authorize")
                    .header("zotero-server-id", "srv1")
                    .json_body(json!({"appName": "Laboro"}));
                then.status(200).json_body(json!({"key": "local-key", "remember": true}));
            });
            let local_create = local.mock(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/users/0/items")
                    .header("zotero-server-id", "srv1")
                    .header("zotero-api-key", "local-key")
                    .body_includes("\"DOI\":\"10.2307/4486062\"");
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "5").json_body(json!({
                    "successful": {}, "success": {"0": "LOCAL001"}, "unchanged": {}, "failed": {}
                }));
            });
            let web_create = creates(&web, "itemType", "WEBITEM1");
            let added = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect("add"),
            );
            assert_eq!(added["results"][0]["status"], "added");
            assert_eq!(added["results"][0]["key"], "LOCAL001");
            assert_eq!(added["context"]["source"], "local-api");
            assert_eq!((authorize.calls(), local_create.calls(), web_create.calls()), (1, 1, 0));
        }

        fn patch_title(version: i64) -> Parameters<WriteItemsParams> {
            Parameters(
                serde_json::from_value(json!({"operations": [{
                    "op": "patch_item", "item_key": "ABCD2345", "expected_version": version,
                    "changes": {"fields": {"title": "New"}}
                }]}))
                .expect("params"),
            )
        }

        fn patches<'a>(zotero: &'a httpmock::MockServer, status: u16, version: &str) -> httpmock::Mock<'a> {
            let version = version.to_owned();
            zotero.mock(move |when, then| {
                when.method(httpmock::Method::PATCH).path("/users/0/items/ABCD2345");
                then.status(status).header(LAST_MODIFIED_VERSION_HEADER, version);
            })
        }

        fn store_key(cache: &Path) {
            std::fs::write(cache.join(crate::zotero::local_write::KEY_FILE), r#"{"keys":{"srv1":"local-key"}}"#)
                .expect("key file");
        }

        #[tokio::test]
        async fn core_write_tools_write_locally_and_conflicts_carry_the_local_version() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            store_key(cache.path());
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1")).await;
            let web_patch = patches(&web, 204, "2200");
            let mut local_patch = local.mock(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/users/0/items/ABCD2345")
                    .header("zotero-server-id", "srv1")
                    .header("zotero-api-key", "local-key")
                    .header("if-unmodified-since-version", "7");
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "8");
            });
            let written = structured_json(&server.zotero_write_items(patch_title(7)).await.expect("written"));
            assert_eq!(written["context"]["source"], "local-api");
            assert_eq!(written["results"][0]["new_version"], 8);
            local_patch.delete();

            // A web version sent to the local API conflicts; the conflict carries the local version.
            patches(&local, 412, "8");
            let conflict = structured_json(&server.zotero_write_items(patch_title(2166)).await.expect("conflict"));
            assert_eq!(conflict["context"]["source"], "local-api");
            assert_eq!(conflict["results"][0]["status"], "conflict");
            assert_eq!(conflict["results"][0]["conflict"]["server_version"], 8);
            assert_eq!(web_patch.calls(), 0, "a conflict is never retried through the web API");
        }

        #[tokio::test]
        async fn the_session_backend_web_writes_through_the_web_api_although_local_can_write() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            store_key(cache.path());
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1"))
                .await
                .with_local_writes(crate::zotero::local_write::LocalKeyStore::new(cache.path()), WriteBackend::Web);
            let (local_patch, web_patch) = (patches(&local, 204, "8"), patches(&web, 204, "2200"));
            let written = structured_json(&server.zotero_write_items(patch_title(2199)).await.expect("written"));
            assert_eq!(written["context"]["source"], "web-api");
            assert_eq!((local_patch.calls(), web_patch.calls()), (0, 1));
        }

        #[tokio::test]
        async fn a_denied_core_write_names_the_server_flag_and_the_config_key() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1")).await;
            local.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/local/authorize");
                then.status(403);
            });
            let web_patch = patches(&web, 204, "2200");
            let error = server.zotero_write_items(patch_title(7)).await.expect_err("denied");
            for named in ["denied", "--write-backend web", "laboro mcp", "write_backend = \"web\""] {
                assert!(error.message.contains(named), "{named}: {}", error.message);
            }
            assert_eq!(web_patch.calls(), 0);

            // A dry run never asks Zotero and names the backend it would use.
            let dry: Parameters<WriteItemsParams> = Parameters(
                serde_json::from_value(json!({"operations": [{"op": "trash_item", "item_key": "ABCD2345",
                    "expected_version": 1}], "options": {"dry_run": true}}))
                .expect("params"),
            );
            let preview = structured_json(&server.zotero_write_items(dry).await.expect("dry run"));
            assert_eq!(preview["context"]["source"], "local-api");
        }

        #[tokio::test]
        async fn a_denied_local_prompt_is_an_error_and_writes_nothing() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1")).await;
            translates(&translator, "10.2307/4486062", "doi");
            local.mock(|when, then| {
                when.method(httpmock::Method::POST).path("/local/authorize");
                then.status(403).json_body(json!({"denied": true}));
            });
            let web_create = creates(&web, "itemType", "WEBITEM1");
            let error = server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect_err("denied");
            assert!(error.message.contains("denied"), "{}", error.message);
            assert_eq!(web_create.calls(), 0, "a denial never falls back to the web API");
        }

        #[tokio::test]
        async fn a_zotero_without_local_writes_falls_back_to_the_web_api_with_a_warning() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = local_and_web_server(&local, &web, &translator, cache.path(), None).await;
            translates(&translator, "10.2307/4486062", "doi");
            let web_create = creates(&web, "itemType", "WEBITEM1");
            let added = structured_json(
                &server.zotero_lookup_identifier(lookup(&["10.2307/4486062"], true)).await.expect("add"),
            );
            assert_eq!(added["results"][0]["key"], "WEBITEM1");
            assert_eq!(added["context"]["source"], "web-api");
            let warnings = added["warnings"].to_string();
            assert!(warnings.contains("no local write API"), "{warnings}");
            assert_eq!(web_create.calls(), 1);
        }

        #[tokio::test]
        async fn malformed_requests_are_invalid_params() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            let error = server.zotero_lookup_identifier(lookup(&[], false)).await.expect_err("empty");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            let error = server.zotero_enrich_items(enrich("not-a-key", false)).await.expect_err("bad key");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            let neither = Parameters(EnrichItemsParams {
                items: vec![EnrichItemTarget {
                    key: None,
                    identifier: None,
                }],
                apply: false,
                refresh: false,
            });
            assert_eq!(server.zotero_enrich_items(neither).await.expect_err("neither").code, ErrorCode::INVALID_PARAMS);
        }
    }
}
