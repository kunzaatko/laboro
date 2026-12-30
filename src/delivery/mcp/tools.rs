//! MCP tool routing and handler adaptation.
//!
//! This module owns the MCP-server struct ([`ZoteroLibraryTools`], aliased as
//! [`LaboroServer`]) and its router handlers — the thin adapters that parse
//! typed request parameters, delegate to the shared [`ZoteroDriver`] selection
//! boundary, and wrap results into structured MCP responses. It also owns the
//! result-shaping helpers (`success`, paging/error mapping, write envelope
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
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::*,
    tool, tool_handler, tool_router,
};

use crate::semantic::search::{SearchError, Searcher, SemanticFilters};
use crate::semantic::usage_log::{Context as UsageContext, UsageLog};

use crate::zotero::TransportEnablement;
use crate::zotero::ZoteroDriver;
use crate::zotero::client::ClientPolicies;
use crate::zotero::config::ZoteroConfig;
use crate::zotero::indexing_source::{ItemSelector, is_item_key};
use crate::zotero::translation::client::TranslatorClient;
use crate::zotero::translation::operation::{self, EnrichRequest, EnrichTarget, LookupRequest, OperationError, Report};
use crate::zotero::transport::ZoteroApiError;
use crate::zotero::{ReadError, WriteOutcome, WriteOutcomeStatus};

use super::call_log::{Call, CallLog};
use super::models::*;
use super::reading::{DocumentStore, Part, PartText};
use super::resources;
use super::scope::{filed, hide_outside, run_checked};
use crate::zotero::item_schema::ItemTypeCatalog;
use crate::zotero::scope::{Scope, is_not_found, not_found};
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
    pub(super) semantic: Result<Arc<Searcher>, String>,
    /// The MinerU result cache for content resources, when configured.
    pub(super) documents: Option<DocumentStore>,
    /// The Zotero item-type catalog, fetched lazily once per process.
    pub(super) schema: Arc<tokio::sync::OnceCell<ItemTypeCatalog>>,
    /// The translation-server client behind the metadata translation tools, or why it is
    /// unavailable.
    translator: Result<Arc<TranslatorClient>, String>,
    /// Where `zotero_semantic_search` records what it spent; `None` disables the log.
    usage_log: Option<UsageLog>,
    /// The most characters one document, section or page read returns (`[mcp].max_response_chars`).
    pub(super) max_response_chars: usize,
    /// The collections the server is limited to (`laboro mcp --scope`); `None` serves the library.
    pub(super) scope: Option<Scope>,
    /// Where every tool call and resource read is logged (`[mcp].log_calls`); `None` logs nothing.
    call_log: Option<Arc<CallLog>>,
    /// Collection names by key, for item summaries: refreshed by every listing of the
    /// collections and when a summary names a key it lacks, cleared by collection writes.
    collection_names: Arc<tokio::sync::RwLock<std::collections::HashMap<String, String>>>,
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
            max_response_chars: crate::config::DEFAULT_MAX_RESPONSE_CHARS,
            scope: None,
            call_log: None,
            collection_names: Arc::default(),
        }
    }

    /// Caps every document, section and page read at `chars` characters.
    pub(crate) fn with_max_response_chars(mut self, chars: usize) -> Self {
        self.max_response_chars = chars;
        self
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

    /// Remembers the library's listings in the library map under `cache_dir`, for shell completion.
    pub(crate) fn with_library_map(mut self, cache_dir: &std::path::Path) -> Self {
        self.driver = self.driver.with_library_map(cache_dir);
        self
    }

    /// Logs every tool call and resource read to `log`.
    pub(crate) fn with_call_log(mut self, log: CallLog) -> Self {
        self.call_log = Some(Arc::new(log));
        self
    }

    /// Records a call in the call log, when one is open.
    fn log_call(
        &self,
        context: &RequestContext<RoleServer>,
        (kind, name, arguments): (&'static str, &str, &serde_json::Value),
        started: std::time::Instant,
        outcome: Result<serde_json::Value, &McpError>,
    ) {
        use serde_json::Value;
        let Some(log) = &self.call_log else {
            return;
        };
        let session = context
            .extensions
            .get::<http::request::Parts>()
            .and_then(|parts| parts.headers.get("mcp-session-id")?.to_str().ok());
        let (result, is_error) = match outcome {
            Ok(result) => {
                let is_error = result.get("isError") == Some(&Value::Bool(true));
                (result, is_error)
            }
            Err(error) => (serde_json::to_value(error).unwrap_or_default(), true),
        };
        log.record(&Call {
            session,
            kind,
            name,
            arguments,
            duration: started.elapsed(),
            result: &result,
            is_error,
        });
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
        writes: bool,
    ) -> WriteEnvelope {
        let mut warnings = report.warnings.clone();
        warnings.extend(preview_hint.map(str::to_owned));
        WriteEnvelope {
            envelope: Envelope {
                warnings,
                partial_failures: failures.collect(),
                ..Envelope::new(summary)
            },
            // A preview writes nothing, so it has no write context.
            context: writes.then(|| self.library_context(report.source, report.version)),
        }
    }

    /// A graceful `zotero_read_document` result without text: no PDF to read, or no Zotero full
    /// text. The reason is the summary and a warning.
    fn document_missing(&self, attachment_key: Option<String>, part: DocumentPart, reason: String) -> CallToolResult {
        let result = ReadDocumentResult {
            envelope: Envelope {
                warnings: vec![reason.clone()],
                ..Envelope::new(reason)
            },
            document: DocumentRead {
                attachment_key,
                part: Some(part),
                ..DocumentRead::default()
            },
        };
        success(&result)
    }

    /// `zotero_read_document` with a `uri`: the resource as `resources/read` returns it, its text
    /// in `document.text` or, for an image, as image content.
    async fn read_document_uri(&self, uri: &str) -> Result<CallToolResult, McpError> {
        let read = self.read_resource_uri(uri).await?;
        let contents = read
            .contents
            .into_iter()
            .next()
            .ok_or_else(|| McpError::internal_error(format!("{uri} returned no contents"), None))?;
        let (text, image) = match contents {
            ResourceContents::TextResourceContents {
                text,
                ..
            } => (Some(text), None),
            ResourceContents::BlobResourceContents {
                blob,
                mime_type,
                ..
            } => (None, Some((blob, mime_type.unwrap_or_else(|| "application/octet-stream".to_owned())))),
            _ => return Err(McpError::internal_error(format!("{uri} returned contents of an unknown kind"), None)),
        };
        let summary = match (&text, &image) {
            (Some(text), _) => format!("Read {uri} ({} characters)", text.chars().count()),
            (None, Some((_, mime))) => format!("Read {uri} ({mime})"),
            (None, None) => format!("Read {uri}"),
        };
        let result = ReadDocumentResult {
            envelope: Envelope::new(summary),
            document: DocumentRead {
                uri: Some(uri.to_owned()),
                text,
                ..DocumentRead::default()
            },
        };
        let mut response = document_response(result);
        if let Some((blob, mime)) = image {
            response.content = vec![ContentBlock::image(blob, mime)];
        }
        Ok(response)
    }

    /// Returns the active library identity for tool result context.
    fn library_context(&self, source: &str, library_version: Option<i64>) -> ToolContext {
        ToolContext {
            library: self.driver.library_identity(),
            source: source.to_owned(),
            library_version,
        }
    }
}

impl ZoteroLibraryTools {
    /// The summaries of search results: their PDF attachments come from one children request per
    /// item that has children, a few at a time; a failed request becomes a warning.
    async fn search_summaries(
        &self,
        svc: &crate::zotero::driver::SelectedReadService<'_>,
        items: &[crate::zotero::Item],
        include: &SearchInclude,
        warnings: &mut Vec<String>,
    ) -> Vec<super::summary::ItemSummary> {
        use futures::StreamExt as _;
        let library = self.driver.library();
        let parents: Vec<String> =
            items.iter().filter(|item| super::summary::has_children(item)).map(|item| item.key.clone()).collect();
        let children: std::collections::HashMap<String, Vec<crate::zotero::Item>> = futures::stream::iter(parents)
            .map(|key| async move {
                let children = svc.attachment_children(&key).await;
                (key, children)
            })
            .buffer_unordered(CHILDREN_IN_FLIGHT)
            .filter_map(|(key, children)| {
                let kept = match children {
                    Ok(children) => Some((key, children.data.into_iter().map(crate::zotero::Item::from).collect())),
                    Err(error) => {
                        warnings.push(format!("could not list the attachments of {key}: {error}"));
                        None
                    }
                };
                std::future::ready(kept)
            })
            .collect()
            .await;
        let mut summaries: Vec<_> = items
            .iter()
            .map(|item| {
                let mut summary = super::summary::summarize(item, library);
                summary.pdfs = super::summary::pdf_attachments(children.get(&item.key).into_iter().flatten());
                summary.fields = include.fields.select(&item.data);
                summary
            })
            .collect();
        self.mark_extracted(&mut summaries).await;
        self.name_collections(&mut summaries).await;
        summaries
    }

    /// Names the collections of `summaries`, listing the collections once when a key is not
    /// known yet; when the listing fails, the names stay absent.
    async fn name_collections(&self, summaries: &mut [super::summary::ItemSummary]) {
        let missing = {
            let names = self.collection_names.read().await;
            summaries
                .iter()
                .flat_map(|summary| &summary.collections)
                .any(|collection| !names.contains_key(&collection.key))
        };
        if missing
            && let Ok(svc) = self.read_service()
            && let Ok(listed) = svc.list_all_collections(false).await
        {
            self.remember_collection_names(&listed).await;
        }
        let names = self.collection_names.read().await;
        for collection in summaries.iter_mut().flat_map(|summary| summary.collections.iter_mut()) {
            collection.name = names.get(&collection.key).cloned();
        }
    }

    /// Replaces the collection names with those of a listing of every collection.
    async fn remember_collection_names(&self, listed: &[crate::zotero::Collection]) {
        *self.collection_names.write().await =
            listed.iter().map(|collection| (collection.key.clone(), collection.data.name.clone())).collect();
    }

    /// Marks the PDF attachments that have a cached extraction, with their page counts and outline
    /// URIs. Without a document store nothing is marked.
    async fn mark_extracted(&self, summaries: &mut [super::summary::ItemSummary]) {
        let Some(store) = self.documents.clone() else {
            return;
        };
        let wanted: Vec<(String, Option<String>)> =
            summaries.iter().flat_map(|summary| &summary.pdfs).map(|pdf| (pdf.key.clone(), pdf.md5.clone())).collect();
        if wanted.is_empty() {
            return;
        }
        let found = tokio::task::spawn_blocking(move || {
            wanted
                .into_iter()
                .filter_map(|(key, md5)| store.cached_pages(&key, md5.as_deref()).map(|pages| (key, pages)))
                .collect::<std::collections::HashMap<_, _>>()
        })
        .await
        .unwrap_or_default();
        for pdf in summaries.iter_mut().flat_map(|summary| summary.pdfs.iter_mut()) {
            if let Some(pages) = found.get(&pdf.key) {
                pdf.extracted = true;
                pdf.pages = *pages;
                pdf.outline = Some(crate::semantic::resource_uri::outline_uri(&pdf.key));
            }
        }
    }
}

/// Children requests one search runs at a time.
pub(super) const CHILDREN_IN_FLIGHT: usize = 8;

/// Most keys one `zotero_get_items` call takes.
const MAX_ITEM_KEYS: usize = 100;

pub type LaboroServer = ZoteroLibraryTools;

#[tool_router(vis = "pub")]
impl ZoteroLibraryTools {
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
    #[tool(annotations(title = "Search items", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<SearchItemsResult>(), description = "Find library items by title, creator and year, or with `query.mode: everything` by all fields \
                       and full text, optionally within a collection, by tags or item types, sorted. Use it for known \
                       papers, authors and exact terms; use `zotero_semantic_search` for questions about what papers \
                       say. Returns item summaries with their PDF attachments; `include.fields` adds all fields or the \
                       ones named. \
                       Pages by `offset` and `limit`; continue with `page.next_offset` until it is absent.")]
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

        if params.filters.collection_key.is_some() && params.filters.include_trashed {
            return Err(McpError::invalid_params(
                "`filters.include_trashed` cannot be combined with `filters.collection_key`",
                None,
            ));
        }
        let scope = self.scope_set().await?;
        if scope.is_some() && params.filters.include_trashed {
            return Err(McpError::invalid_params("`filters.include_trashed` is unavailable in this library", None));
        }
        let search_params = crate::zotero::SearchParams {
            query: &params.query.text,
            qmode: qmode_str,
            collection_key: params.filters.collection_key.as_deref(),
            tags_all: &params.filters.tags_all,
            tags_any: &params.filters.tags_any,
            item_types: &params.filters.item_types,
            include_trashed: params.filters.include_trashed,
            sort_field,
            sort_direction,
            limit: params.limit,
            offset: params.offset,
        };

        let svc = self.read_service()?;
        let resp = match (&scope, search_params.collection_key) {
            (Some(set), Some(key)) if !set.has_collection(key) => Err(not_found()),
            (Some(set), None) => set.search(&svc, &search_params).await,
            _ => svc.search_items_advanced(&search_params).await,
        }
        .map_err(map_read_error)?;

        let page = page_info(params.offset, resp.total_results, resp.data.len(), params.limit);

        let mut warnings = Vec::new();
        let mut items = self.search_summaries(&svc, &resp.data, &params.include, &mut warnings).await;
        if let Some(set) = scope.as_deref() {
            items.iter_mut().for_each(|summary| hide_outside(summary, set));
        }

        let result = SearchItemsResult {
            envelope: Envelope {
                warnings,
                ..Envelope::new(format!("Found {} item(s) matching '{}'", page.returned, params.query.text))
            },
            items,
            page: Some(page),
        };
        Ok(success(&result))
    }

    /// Searches the indexed PDF passages by meaning.
    ///
    /// Distinct from `zotero_search_items` (native metadata search): this runs a configured
    /// retrieval profile over the points written by `laboro index sync`. Hits carry everything
    /// needed to cite them from the Qdrant payload; no Zotero request is made.
    #[tool(annotations(title = "Semantic search", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<SemanticSearchResult>(), description = "Search the indexed library by meaning or keywords with a retrieval profile. Use it for \
                       conceptual questions and to find passages to cite; use `zotero_search_items` for titles, authors \
                       and exact fields. Returns the best passages (level chunk: item key, pages, text, and in \
                       `matched` the equations, figures or tables that matched) or papers (level document: \
                       abstract), as the profile defines, and once per item its title, creators, year, DOI and \
                       citation key in `items`. Start with a small `limit` and read a hit's `section` rather than \
                       searching again. `profile` picks a configured \
                       profile (the server instructions and laboro://docs/semantic/retrieval-profiles describe them). \
                       `score` compares only within one response. A profile with a relevance threshold returns no hits \
                       when nothing is relevant: that is an answer, not a failure. `filter` restricts the search with \
                       Qdrant's filter structure over Laboro's fields (laboro://docs/semantic/filtering), e.g. \
                       {\"must\": [{\"key\": \"year\", \"range\": {\"gte\": 2020}}]}. Reference lists are left out \
                       unless `include_bibliography` is set; `detail: full` adds references and page URIs. For more \
                       context, read a chunk hit's `section` or a document hit's outline with zotero_read_document. \
                       Needs `laboro index sync` to have run.")]
    async fn zotero_semantic_search(
        &self,
        Parameters(params): Parameters<SemanticSearchParams>,
    ) -> Result<CallToolResult, McpError> {
        let query = params.validated_query().map_err(|message| McpError::invalid_params(message, None))?.to_owned();
        let searcher = self.semantic.as_ref().map_err(|message| {
            McpError::internal_error(
                format!("{message}. Only the user can change this (the configuration or the MCP server's environment, then a restart)."),
                None,
            )
        })?;
        let filter = params
            .filter
            .as_ref()
            .map(crate::semantic::filter::check)
            .transpose()
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        let scope = self.scope_set().await?;
        let filters = SemanticFilters {
            filter,
            include_bibliography: params.include_bibliography,
            collections: scope.as_ref().map(|set| set.collections().cloned().collect()),
        };
        let mut searched = searcher
            .search(&query, params.limit, &filters, params.profile.as_deref())
            .await
            .map_err(|error| search_failure(&error))?;
        // The payload is as of the last sync: a hit whose item has left the scope since is dropped.
        if let Some(set) = scope.as_deref()
            && !searched.hits.is_empty()
        {
            let keys: Vec<String> = searched.hits.iter().map(|hit| hit.item_key.clone()).collect();
            let held = set.held(&self.read_service()?, &keys).await.map_err(map_read_error)?;
            searched.hits.retain(|hit| held.contains(&hit.item_key));
        }
        if let Some(log) = &self.usage_log {
            log.record(&searched.spent, &UsageContext::now("mcp", Some("zotero_semantic_search"))).await;
        }
        let profile =
            searcher.profile(params.profile.as_deref()).map(|profile| profile.name.clone()).unwrap_or_default();
        let summary = match searched.abstention(&profile) {
            Some(abstention) => format!("Found no hits matching '{query}': {abstention}"),
            None => format!("Found {} hit(s) matching '{query}' with profile {profile}", searched.hits.len()),
        };
        let mut hits = searched.hits;
        let mut warnings = Vec::new();
        self.link_hits(&mut hits, &mut warnings).await;
        trim_hits(&mut hits, params.detail);
        let result = SemanticSearchResult {
            envelope: Envelope {
                warnings,
                ..Envelope::new(summary)
            },
            items: crate::semantic::search::hit_items(&hits),
            hits,
        };
        Ok(success(&result))
    }

    /// Gets one or more Zotero items by key with optional expansions.
    ///
    /// Uses the active configured library.
    #[tool(annotations(title = "Get items", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<GetItemsResult>(), description = "Get many Zotero items in one call: pass every key you need in `item_keys` (up to 100) instead of \
                       calling once per item. Each item is summarized (key, citation key, title, creators, year, type, \
                       DOI, collections with names, tags, PDF attachments with their outline URI, Zotero link); \
                       `include` adds fields (all, or the ones named), notes, attachment records or Zotero full \
                       text. A search hit already gives its item's title, creators, year, DOI and citation key.")]
    async fn zotero_get_items(
        &self,
        Parameters(params): Parameters<GetItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        // F2: Validate non-empty item_keys.
        if params.item_keys.is_empty() {
            return Err(McpError::invalid_params("item_keys must contain at least one key", None));
        }

        let svc = self.read_service()?;
        if params.item_keys.len() > MAX_ITEM_KEYS {
            return Err(McpError::invalid_params(format!("item_keys holds at most {MAX_ITEM_KEYS} keys"), None));
        }
        // Outside the scope a key is not found; its item is not read further.
        let scope = self.scope_set().await?;
        let mut failures = Vec::new();
        let mut keys = params.item_keys.clone();
        if let Some(set) = scope.as_deref() {
            keys.clear();
            for key in &params.item_keys {
                match set.item(&svc, key).await {
                    Ok(_) => keys.push(key.clone()),
                    Err(error) => failures.push(PartialFailure {
                        target: key.clone(),
                        message: error.to_string(),
                        retryable: !is_not_found(&error),
                    }),
                }
            }
        }
        // Attachments are always read: the summary lists the PDFs.
        let (bundles, read_failures, warnings, _) = svc
            .get_items_with_expansions(&keys, params.include.notes, true, params.include.fulltext.clone())
            .await
            .map_err(map_read_error)?;
        failures.extend(read_failures);

        let library = self.driver.library();
        let (mut summaries, expansions): (Vec<_>, Vec<_>) = bundles
            .into_iter()
            .map(|bundle| {
                let mut summary = super::summary::summarize(&bundle.item, library);
                summary.pdfs = super::summary::pdf_attachments(bundle.attachments.iter().flatten());
                summary.fields = params.include.fields.select(&bundle.item.data);
                if let Some(set) = scope.as_deref() {
                    hide_outside(&mut summary, set);
                }
                let attachments = bundle.attachments.filter(|_| params.include.attachments);
                (summary, (bundle.notes, attachments, bundle.fulltext))
            })
            .unzip();
        self.mark_extracted(&mut summaries).await;
        self.name_collections(&mut summaries).await;
        let items: Vec<_> = summaries
            .into_iter()
            .zip(expansions)
            .map(|(summary, (notes, attachments, fulltext))| super::summary::ItemDetail {
                summary,
                notes,
                attachments,
                fulltext,
            })
            .collect();

        let result = GetItemsResult {
            envelope: Envelope {
                warnings,
                partial_failures: failures,
                ..Envelope::new(format!("Retrieved {} of {} requested item(s)", items.len(), params.item_keys.len()))
            },
            items,
        };
        Ok(success(&result))
    }

    /// Lists the Zotero collection tree.
    ///
    /// Uses the active configured library.
    #[tool(annotations(title = "List collections", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<ListCollectionsResult>(), description = "List the library's collections as one tree in one call: key, name, parent, item count and \
                       subcollections of each. `parent` returns only that collection and its subcollections. Collection \
                       filters of the other tools take these keys, not names.")]
    async fn zotero_list_collections(
        &self,
        Parameters(params): Parameters<ListCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let svc = self.read_service()?;
        let mut listed = svc.list_all_collections(params.include_trashed).await.map_err(map_read_error)?;
        self.driver.remember_collections(&listed).await;
        self.remember_collection_names(&listed).await;
        let scope = self.scope_set().await?;
        if let Some(set) = scope.as_deref() {
            listed.retain(|collection| set.has_collection(&collection.key));
        }
        let mut collections = super::summary::collection_tree(&listed, params.parent.as_deref()).map_err(|error| {
            McpError::invalid_params(format!("{error}; list the collections without `parent`"), None)
        })?;
        // The scoped collections are the roots.
        if let Some(set) = scope.as_deref() {
            for node in &mut collections {
                node.parent = node.parent.take().filter(|parent| set.has_collection(parent));
            }
        }
        let summary = match params.parent.as_deref() {
            Some(parent) => format!("Collection {parent} and its subcollections"),
            None => format!("{} collection(s), {} at the top level", listed.len(), collections.len()),
        };
        let result = ListCollectionsResult {
            envelope: Envelope::new(summary),
            collections,
        };
        Ok(success(&result))
    }

    /// Lists Zotero tags with filters and pagination.
    ///
    /// Uses the active configured library.
    #[tool(annotations(title = "List tags", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<ListTagsResult>(), description = "List the tags in use, optionally those starting with `prefix` or used in one collection. Use it \
                       to find exact tag names for the tag filters of `zotero_search_items` and \
                       `zotero_semantic_search`. Pages by `offset` and `limit`; continue with `page.next_offset` until \
                       it is absent.")]
    async fn zotero_list_tags(
        &self,
        Parameters(params): Parameters<ListTagsParams>,
    ) -> Result<CallToolResult, McpError> {
        let filters = params.filters.as_ref();
        if filters.is_some_and(|f| f.prefix.is_some() && f.collection_key.is_some()) {
            return Err(McpError::invalid_params(
                "`filters.prefix` cannot be combined with `filters.collection_key`",
                None,
            ));
        }
        let list_params = crate::zotero::TagListParams {
            prefix: filters.and_then(|f| f.prefix.as_deref()),
            collection_key: filters.and_then(|f| f.collection_key.as_deref()),
            limit: params.limit,
            offset: params.offset,
        };

        let svc = self.read_service()?;
        let resp = match (self.scope_set().await?, list_params.collection_key) {
            (Some(set), Some(key)) if !set.has_collection(key) => Err(not_found()),
            (Some(_), Some(key)) => svc.collection_item_tags(key, params.limit, params.offset).await,
            (Some(set), None) => set.tags(&svc, &list_params).await,
            (None, _) => svc.list_tags_paged(&list_params).await,
        }
        .map_err(map_read_error)?;
        self.driver.remember_tags(&resp.data).await;

        let page = page_info(params.offset, resp.total_results, resp.data.len(), params.limit);

        let result = ListTagsResult {
            envelope: Envelope::new(format!("Found {} tag(s)", page.returned)),
            tags: resp.data,
            page: Some(page),
        };
        Ok(success(&result))
    }

    /// Reads one part of an attachment, as the attachment resources do.
    #[tool(annotations(title = "Read document", read_only_hint = true, open_world_hint = false), output_schema = schema_for_output::<ReadDocumentResult>(), description = "Read a PDF attachment step by step, cheapest first, by `attachment_key` and `part`: `outline` \
                       (every section's position, pages and size in tokens and characters, its images, tables and \
                       equations, and the size of the whole document and of Zotero's full text; no body text), \
                       `section` (one section by its outline position, e.g. `2.3`: its own text and its subsections' \
                       summaries; a hit's `section` URI ends in it), `pages` (`pages.start` to `pages.end`, whole \
                       pages while they fit; `next_page` says where to go on), `figures` (every figure and table with \
                       its page, caption and image URI, no body text), `document` (the whole extracted Markdown) or \
                       `fulltext` (Zotero's full text). `attachment_key` may be a \
                       regular item's key to read its first PDF. Instead, `uri` reads any laboro:// URI as given by a \
                       hit, an outline, an image link in returned Markdown or a description (documentation, facets, \
                       abstracts); images come back as image content. A long text is cut at a paragraph and ends with \
                       how to read on. Extracted parts need `laboro index sync` to have run.")]
    async fn zotero_read_document(
        &self,
        Parameters(params): Parameters<ReadDocumentParams>,
    ) -> Result<CallToolResult, McpError> {
        if let Some(uri) = &params.uri {
            if params.attachment_key.is_some() || params.part.is_some() || params.offset != 0 {
                return Err(McpError::invalid_params(
                    "pass either `uri` (with `?offset=N` to read on) or `attachment_key` and `part`",
                    None,
                ));
            }
            return self.read_document_uri(uri).await;
        }
        let (Some(attachment_key), Some(document_part)) = (&params.attachment_key, params.part) else {
            return Err(McpError::invalid_params("pass `attachment_key` and `part`, or a `uri`", None));
        };
        let part =
            match document_part {
                DocumentPart::Outline => Part::Outline,
                DocumentPart::Document => Part::Document,
                DocumentPart::Fulltext => Part::Fulltext,
                DocumentPart::Figures => Part::Figures,
                DocumentPart::Section => {
                    Part::Section(params.section.clone().filter(|section| !section.trim().is_empty()).ok_or_else(
                        || McpError::invalid_params("part `section` needs `section`, e.g. \"2.1\"", None),
                    )?)
                }
                DocumentPart::Pages => {
                    let pages = params.pages.as_ref().ok_or_else(|| {
                        McpError::invalid_params("part `pages` needs `pages` with `start` (and `end`)", None)
                    })?;
                    let end = pages.end.unwrap_or(pages.start);
                    if pages.start == 0 || end < pages.start {
                        return Err(McpError::invalid_params(
                            "pages are 1-based and `end` must not be before `start`",
                            None,
                        ));
                    }
                    Part::Pages(pages.start, end)
                }
            };
        if params.section.is_some() && !matches!(part, Part::Section(_)) {
            return Err(McpError::invalid_params("`section` is only valid with part `section`", None));
        }
        if params.pages.is_some() && !matches!(part, Part::Pages(..)) {
            return Err(McpError::invalid_params("`pages` is only valid with part `pages`", None));
        }
        self.read_service()?;
        let attachment = match self.resolve_attachment(attachment_key).await? {
            Ok(attachment) => attachment,
            Err(reason) => return Ok(self.document_missing(None, document_part, reason)),
        };
        let limit = self.max_response_chars;
        if let Part::Pages(start, end) = part {
            let extraction = self.extraction(&attachment).await?;
            let read = super::reading::read_pages(&extraction, (start, end), params.offset, limit)
                .map_err(|message| McpError::invalid_params(format!("{}: {message}", attachment.key), None))?;
            let (first, last) = read.pages;
            let mut summary = format!("Read pages {first} to {last} of attachment {}", attachment.key);
            if let Some(next) = read.next_offset {
                summary.push_str(&format!("; page {first} continues at offset {next}"));
            } else if let Some(next) = read.next_page {
                summary.push_str(&format!("; continue with page {next}"));
            }
            let result = ReadDocumentResult {
                envelope: Envelope::new(summary),
                document: DocumentRead {
                    attachment_key: Some(attachment.key.clone()),
                    part: Some(document_part),
                    total_chars: Some(read.total_chars),
                    offset: Some(read.offset),
                    next_offset: read.next_offset,
                    pages: Some(PageRange {
                        start: first,
                        end: Some(last),
                    }),
                    next_page: read.next_page,
                    text: Some(read.text),
                    ..DocumentRead::default()
                },
            };
            return Ok(document_response(result));
        }
        let text = match self.part_text(&attachment, &part).await? {
            PartText::Text(text) => text,
            PartText::Missing(reason) => {
                return Ok(self.document_missing(Some(attachment.key), document_part, reason));
            }
        };
        let excerpt = super::reading::excerpt(&text, params.offset, limit)
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        let body = excerpt.render(limit, |next| format!("`zotero_read_document` with `offset` = {next}"));
        let summary = match excerpt.next_offset() {
            Some(next) => format!(
                "Read {} of attachment {}: characters {} to {next} of {}; continue at offset {next}",
                part_name(document_part),
                attachment.key,
                excerpt.offset,
                excerpt.total
            ),
            None => format!(
                "Read {} of attachment {} ({} characters)",
                part_name(document_part),
                attachment.key,
                excerpt.total
            ),
        };
        let result = ReadDocumentResult {
            envelope: Envelope::new(summary),
            document: DocumentRead {
                attachment_key: Some(attachment.key.clone()),
                part: Some(document_part),
                total_chars: Some(excerpt.total),
                offset: Some(excerpt.offset),
                next_offset: excerpt.next_offset(),
                text: Some(body),
                ..DocumentRead::default()
            },
        };
        Ok(document_response(result))
    }

    // --- V1 Write tools ---

    /// Batch item mutations: create, patch, trash, notes, tags, relations, collection membership.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(annotations(title = "Write items", read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false), output_schema = schema_for_output::<WriteResultEnvelope>(), description = "Create, patch and trash items; create and edit notes; change tags, relations and collections, in \
                       one batch. For a paper with a DOI, ISBN, PMID or arXiv ID, use `zotero_lookup_identifier` \
                       instead of `create_item`. Laboro supplies object versions itself; a `conflict` outcome means the \
                       object changed while it was written: read it and retry. `context.source` names the API written \
                       to; the first local write may wait until the user allows Laboro in Zotero, and a denial writes \
                       nothing.")]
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
        let outcomes = match self.scope_set().await? {
            None => svc.execute_item_operations(&params.operations, &options).await,
            Some(set) => {
                let checked = self.check_items(&set, params.operations).await?;
                let (svc, options) = (&svc, &options);
                run_checked(checked, options.atomic, |op| async move {
                    svc.execute_item_operations(std::slice::from_ref(&op), options).await
                })
                .await
            }
        };

        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "items");
        Ok(success(&envelope))
    }

    /// Batch collection mutations: create, rename, reparent, trash.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(annotations(title = "Write collections", read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false), output_schema = schema_for_output::<WriteResultEnvelope>(), description = "Create, rename, reparent and trash collections in one batch. Laboro supplies object versions \
                       itself; a `conflict` outcome means the object changed while it was written: read it and retry. \
                       `context.source` names the API written to; the first local write may wait until the user allows \
                       Laboro in Zotero, and a denial writes nothing.")]
    async fn zotero_write_collections(
        &self,
        Parameters(params): Parameters<WriteCollectionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = params.options.unwrap_or_default();
        let svc = self.write_service(&options).await?;
        let outcomes = match self.scope_set().await? {
            None => svc.execute_collection_operations(&params.operations, &options).await,
            Some(set) => {
                let checked = Self::check_collections(&set, params.operations);
                let (svc, options) = (&svc, &options);
                run_checked(checked, options.atomic, |op| async move {
                    svc.execute_collection_operations(std::slice::from_ref(&op), options).await
                })
                .await
            }
        };

        self.collection_names.write().await.clear();
        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "collections");
        Ok(success(&envelope))
    }

    /// Batch attachment operations: attach file, replace file, trash.
    ///
    /// Uses the active configured library and the session's write backend.
    #[tool(annotations(title = "Write attachments", read_only_hint = false, destructive_hint = true, idempotent_hint = false, open_world_hint = false), output_schema = schema_for_output::<WriteResultEnvelope>(), description = "Attach local files to items, replace an attachment's file, or trash attachments, in one batch. \
                       Laboro supplies object versions itself; a `conflict` outcome means the object changed while it \
                       was written: read it and retry. `context.source` names the API written to; the first local write \
                       may wait until the user allows Laboro in Zotero, and a denial writes nothing.")]
    async fn zotero_write_attachments(
        &self,
        Parameters(params): Parameters<WriteAttachmentsParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = params.options.unwrap_or_default();
        let svc = self.write_service(&options).await?;
        let outcomes = match self.scope_set().await? {
            None => svc.execute_attachment_operations(&params.operations, &options).await,
            Some(set) => {
                let checked = self.check_attachments(&set, params.operations).await?;
                let (svc, options) = (&svc, &options);
                run_checked(checked, options.atomic, |op| async move {
                    svc.execute_attachment_operations(std::slice::from_ref(&op), options).await
                })
                .await
            }
        };

        let envelope = build_write_envelope(self, &svc, &outcomes, &options, "attachments");
        Ok(success(&envelope))
    }

    // --- Metadata translation tools (reads local-first; writes through the selected write backend) ---

    /// Looks up identifiers with the Zotero translators and optionally adds them.
    #[tool(annotations(title = "Look up identifiers", read_only_hint = false, destructive_hint = false, idempotent_hint = false, open_world_hint = true), output_schema = schema_for_output::<LookupIdentifierResult>(), description = "Look up DOIs, ISBNs, PMIDs or arXiv IDs with Zotero's translators (the translation \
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
                       attached never undoes the item. `context.source` names the API written to; the first local \
                       write may wait until the user allows Laboro in Zotero, and a denial writes nothing. Answers are cached for 7 days, so \
                       a preview followed by `add: true` looks each \
                       identifier up once; `refresh: true` asks the translation server again. Translators can \
                       return wrong or malformed metadata: review it before adding.")]
    async fn zotero_lookup_identifier(
        &self,
        Parameters(params): Parameters<LookupIdentifierParams>,
    ) -> Result<CallToolResult, McpError> {
        check_count("identifiers", params.identifiers.len())?;
        let translator = self.translator()?;
        let catalog = self.item_types().await?;
        let scope = self.scope_set().await?;
        let collections = match scope.as_deref() {
            Some(set) => filed("lookup", set, &params.collections).map_err(|outcome| {
                let message = outcome.error_message.unwrap_or_default();
                McpError::invalid_params(format!("{}: {message}", outcome.target_key.unwrap_or_default()), None)
            })?,
            None => params.collections,
        };
        let request = LookupRequest {
            identifiers: params.identifiers,
            add: params.add,
            allow_duplicate: params.allow_duplicate,
            collections,
            tags: params.tags,
            refresh: params.refresh,
            scope,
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
            envelope: self.translation_envelope(&report, summary, failures, hint, request.add),
            results: report.results,
        };
        Ok(success(&result))
    }

    /// Fills empty fields of library items from their identifiers.
    #[tool(annotations(title = "Enrich items", read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = true), output_schema = schema_for_output::<EnrichItemsResult>(), description = "Fill empty metadata fields of library items from their DOI, ISBN, PMID or arXiv ID with \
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
                       `attached`, `none_found` or `failed`; the PDF never changes the item's status. \
                       `context.source` names the API written to; the first local write may wait until the user \
                       allows Laboro in Zotero, and a denial writes nothing. Answers are cached for 7 \
                       days, so a preview followed by `apply: true` looks each identifier up once; \
                       `refresh: true` asks the translation server again. Translators can return wrong or \
                       malformed metadata: review the preview before applying.")]
    async fn zotero_enrich_items(
        &self,
        Parameters(params): Parameters<EnrichItemsParams>,
    ) -> Result<CallToolResult, McpError> {
        check_count("items", params.items.len())?;
        let mut targets = Vec::with_capacity(params.items.len());
        for target in params.items {
            let item = match target.key {
                Some(key) if is_item_key(&key) => Some(ItemSelector::Key(key)),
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
            scope: self.scope_set().await?,
            ..EnrichRequest::default()
        };
        let report = operation::enrich(&self.driver, translator, catalog, &request, None, &|_| {})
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
            envelope: self.translation_envelope(&report, summary, failures, hint, request.apply),
            results: report.results,
        };
        Ok(success(&result))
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

/// States the configured response limit in the read tool's description.
fn with_response_limit(tool: &mut Tool, limit: usize) {
    let description = tool.description.as_deref().unwrap_or_default();
    tool.description = Some(
        format!("{description} One response holds at most ≈{} tokens ({limit} characters).", limit.div_ceil(4)).into(),
    );
}

/// Tools come from the router; resources and instructions from [`resources`].
#[tool_handler]
impl ServerHandler for ZoteroLibraryTools {
    /// Runs a tool; a known tool's failure is a tool result with `isError`, which clients show the
    /// model, not a protocol error. An unknown tool stays a protocol error.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let started = std::time::Instant::now();
        let logged = self.call_log.is_some().then(|| {
            let arguments = request.arguments.clone().map_or(serde_json::Value::Null, serde_json::Value::Object);
            (request.name.to_string(), arguments, context.clone())
        });
        let router = Self::tool_router();
        let known = router.has_route(&request.name);
        let called = router.call(rmcp::handler::server::tool::ToolCallContext::new(self, request, context)).await;
        let called = match called {
            Err(error) if known => Ok(CallToolResult::error(vec![ContentBlock::text(error.message)]).into()),
            called => called,
        };
        if let Some((name, arguments, context)) = &logged {
            let result = match &called {
                Ok(CallToolResponse::Complete(result)) => Ok(serde_json::to_value(result).unwrap_or_default()),
                Ok(_) => Ok(serde_json::Value::Null),
                Err(error) => Err(error),
            };
            self.log_call(context, ("tool", name, arguments), started, result);
        }
        called
    }

    fn get_info(&self) -> ServerConfig {
        resources::server_info(self.semantic.as_deref().map_err(String::as_str), self.scope.is_some())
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
        for tool in &mut tools {
            match (tool.name.as_ref(), &self.semantic) {
                ("zotero_semantic_search", Ok(searcher)) => with_profile_enum(tool, searcher.profiles()),
                ("zotero_read_document", _) => with_response_limit(tool, self.max_response_chars),
                _ => {}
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
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let started = std::time::Instant::now();
        let read = self.read_resource_uri(&request.uri).await;
        let result = read.as_ref().map(|contents| serde_json::to_value(contents).unwrap_or_default());
        self.log_call(&context, ("resource", &request.uri, &serde_json::Value::Null), started, result);
        read.map(Into::into)
    }
}

// =========================================================================
// Helpers
// =========================================================================

/// What went wrong in a semantic search, for the agent: what failed, whether retrying can help and
/// what only the user can fix.
fn search_failure(error: &SearchError) -> McpError {
    let attempts = crate::retry::MODEL_RETRY.total_attempts;
    match error {
        SearchError::UnknownProfile {
            ..
        } => McpError::invalid_params(error.to_string(), None),
        _ if error.is_rate_limited() => McpError::internal_error(
            format!(
                "The search did not run: the provider rate-limited it (HTTP 429) through {attempts} attempts with \
                 backoff ({error}). It would have run without the rate limit: retry in a minute or run fewer \
                 searches at once."
            ),
            None,
        ),
        SearchError::Unavailable {
            ..
        } => McpError::internal_error(
            format!(
                "{error}. The user has to fix this in the MCP server's environment or configuration and restart \
                 the server; other profiles may work."
            ),
            None,
        ),
        SearchError::CollectionMissing {
            ..
        } => McpError::internal_error(format!("The index is not built: {error}. Only the user can run this."), None),
        SearchError::Qdrant(crate::semantic::qdrant::QdrantError::Unreachable {
            ..
        }) => McpError::internal_error(
            format!(
                "The search did not run: {error}. The user has to start Qdrant (`just services-up`); retry the search \
                 once it runs."
            ),
            None,
        ),
        _ => McpError::internal_error(format!("The search failed: {error}"), None),
    }
}

/// A read's result: the whole result as `structuredContent`, and as `content` only the text read
/// (which ends with how to read on), so the text is not sent a second time inside a JSON copy.
fn document_response(result: ReadDocumentResult) -> CallToolResult {
    let mut response = success(&result);
    if let Some(text) = result.document.text {
        response.content = vec![ContentBlock::text(text)];
    }
    response
}

/// Leaves out of concise hits their references and the page URIs of their resources.
fn trim_hits(hits: &mut [crate::semantic::search::SearchHit], detail: HitDetail) {
    if detail == HitDetail::Concise {
        for hit in hits {
            hit.references.clear();
            hit.resources.retain(|uri| !uri.contains("/pages/"));
        }
    }
}

/// Wraps a result into a successful [`CallToolResult`]: the result as `structuredContent`, which
/// the tool's `outputSchema` describes, and its JSON as a text block for clients that read
/// `content`.
fn success(result: &impl serde::Serialize) -> CallToolResult {
    match serde_json::to_value(result) {
        Ok(value) => CallToolResult::structured(value),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("Failed to serialize response: {e}"))]),
    }
}

/// The pagination metadata of a page of `returned` results read from `offset` with the caller's
/// `limit`. The next page starts after the results returned, never after the requested limit (which
/// Zotero caps); without `Total-Results`, a full page means more may follow.
fn page_info(offset: u64, total: Option<u64>, returned: usize, limit: Option<usize>) -> PageInfo {
    let next = offset + returned as u64;
    let more = match total {
        Some(total) => next < total,
        None => returned > 0 && returned as u64 >= crate::zotero::service::page_size(limit).get(),
    };
    PageInfo {
        offset,
        returned,
        total,
        next_offset: (more && returned > 0).then_some(next),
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
        envelope: WriteEnvelope {
            envelope: Envelope {
                warnings,
                partial_failures,
                ..Envelope::new(summary)
            },
            context: Some(server.library_context(selected.source_label(), latest_version)),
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
pub(super) fn is_no_fulltext(e: &ReadError) -> bool {
    matches!(
        &e.0,
        ZoteroApiError::Api {
            status: 404,
            ..
        }
    )
}

/// The part's name in summaries.
fn part_name(part: DocumentPart) -> &'static str {
    match part {
        DocumentPart::Outline => "the outline",
        DocumentPart::Section => "a section",
        DocumentPart::Pages => "pages",
        DocumentPart::Figures => "the figures and tables",
        DocumentPart::Document => "the document",
        DocumentPart::Fulltext => "Zotero's full text",
    }
}

/// Maps a [`ReadError`] to an MCP error response.
pub(super) fn map_read_error(e: ReadError) -> McpError {
    let message = format!("{e}");
    match &e.0 {
        ZoteroApiError::Config(_) => McpError::invalid_params(message, None),
        ZoteroApiError::Api {
            status,
            ..
        } if *status == 404 => McpError::invalid_params(message, None),
        _ => McpError::internal_error(message, None),
    }
}

#[cfg(test)]
mod tests {

    /// Locks the versioned contract of each MCP tool the server exposes.
    ///
    /// The `#[tool_router]` macro compiles the static tool metadata (names,
    /// descriptions, parameter JSON schemas) at build time, so this test needs
    /// no server instance, env vars, or network — mirroring `examples/list_tools.rs`.
    ///
    /// Every tool in the router is snapshotted under its own name with `insta`, so
    /// a contract change (a renamed/added/removed tool, an altered description, a
    /// shifted parameter schema) fails here and is deliberately reviewed via
    /// `cargo insta review`.
    ///
    /// See ARCHITECTURE.md §V1 MCP Tool Catalog for the intended tool set.
    #[test]
    fn mcp_tool_surface_snapshot() {
        for tool in &LaboroServer::tool_router().list_all() {
            let definition = serde_json::to_string_pretty(tool).expect("tool definition serializes");
            insta::assert_snapshot!(format!("mcp_tool_surface_snapshot__{}", tool.name), definition);
        }
    }

    use super::*;
    use crate::zotero::client::no_throttle_no_backoff_policies;
    use crate::zotero::driver::{TransportEnablement, WriteBackend};
    use crate::zotero::generated::zotero_web::types;
    use crate::zotero::transport::LAST_MODIFIED_VERSION_HEADER;

    use crate::zotero::test_fixtures::{MockServerExt, config_at_urls, item, mock_current_key_ok, mock_versions_ok};

    fn structured_json(result: &CallToolResult) -> serde_json::Value {
        let value = result.structured_content.clone().expect("results carry structured content");
        let tools = LaboroServer::tool_router().list_all();
        assert!(
            tools.iter().any(|tool| output_errors(tool, &value).is_empty()),
            "a result must match some tool's output schema: {value}"
        );
        value
    }

    /// Where `value` breaks `tool`'s published output schema.
    fn output_errors(tool: &Tool, value: &serde_json::Value) -> Vec<String> {
        let schema =
            serde_json::Value::Object(tool.output_schema.as_deref().expect("every tool has an output schema").clone());
        let validator = jsonschema::validator_for(&schema).expect("output schema compiles");
        validator.iter_errors(value).map(|error| format!("{} at {}", error, error.instance_path())).collect()
    }

    /// Checks a result against the output schema the named tool publishes.
    fn assert_matches_output_schema(name: &str, result: &CallToolResult) {
        let tool =
            LaboroServer::tool_router().list_all().into_iter().find(|tool| tool.name == name).expect("tool exists");
        let value = result.structured_content.as_ref().expect("results carry structured content");
        assert_eq!(output_errors(&tool, value), Vec::<String>::new(), "{name} result against its output schema");
        assert_eq!(result.content.len(), 1, "{name} result has one JSON text copy");
    }

    // --- validate_set_vs_incremental ---

    #[test]
    fn semantic_search_params_validate_query_and_limit() {
        use serde_json::json;
        let parse = |value: serde_json::Value| serde_json::from_value::<SemanticSearchParams>(value).expect("params");
        let ok = parse(json!({"query": "  attention  "}));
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

    // --- AttachmentOperation deserialization ---

    // --- WriteResultEnvelope wire shape ---

    /// Pins the MCP wire format of a write result: the flattened envelope with a success, a conflict,
    /// a warning and a partial failure.
    #[test]
    fn write_result_envelope_snapshot() {
        let mut envelope = WriteEnvelope {
            envelope: Envelope::new("1 succeeded, 1 conflict"),
            context: Some(test_context("local-api")),
        };
        envelope.envelope.warnings.push("writing through the web API: Zotero is not running".into());
        envelope.envelope.partial_failures.push(PartialFailure {
            target: "KEY2".into(),
            message: "Version conflict".into(),
            retryable: true,
        });
        let conflict = crate::zotero::contracts::WriteError::Conflict {
            item_key: "KEY2".into(),
            expected_version: 7,
            server_version: Some(9),
        };
        let result = WriteResultEnvelope {
            envelope,
            results: vec![
                WriteOutcome::success("create_item", Some("KEY1".into()), Some(42)),
                WriteOutcome::conflict("patch_item", "KEY2", &conflict),
            ],
        };
        insta::assert_snapshot!(serde_json::to_string_pretty(&result).expect("serializes"));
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

    // ===================================================================
    // build_write_envelope reports the selected write backend
    // ===================================================================
    // This exercises the actual envelope builder used by all write handlers.

    /// A server over a mocked web API only (no local transport).
    async fn web_only_server(web: &httpmock::MockServer) -> LaboroServer {
        mock_current_key_ok(web, "test-key");
        mock_versions_ok(web, Some("test-key"));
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
        assert_eq!(
            envelope.envelope.context.expect("a write has context").source,
            "web-api",
            "without a local API writes go to the web API"
        );
    }

    #[tokio::test]
    async fn build_write_envelope_with_empty_outcomes_has_zero_results() {
        let web = httpmock::MockServer::start();
        let server = web_only_server(&web).await;
        let selected = server.driver.dry_run_write_service().expect("web writes");
        let envelope = build_write_envelope(&server, &selected, &[], &WriteOptions::default(), "items");
        assert!(envelope.results.is_empty());
        assert!(envelope.envelope.envelope.partial_failures.is_empty());
        assert!(!envelope.envelope.envelope.summary.is_empty(), "summary must be non-empty even with zero operations");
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
    fn pages_advance_by_the_results_returned() {
        let page = |offset, total, returned, limit| page_info(offset, total, returned, limit).next_offset;
        // A limit above the cap gets 100 results; the next page starts after them.
        assert_eq!(page(0, Some(230), 100, Some(500)), Some(100));
        assert_eq!(page(200, Some(230), 30, Some(50)), None, "the last page");
        assert_eq!(page(100, Some(200), 100, None), None, "exactly at the end");
        // Without Total-Results a full page (at the capped size) means more may follow.
        assert_eq!(page(0, None, 100, Some(500)), Some(100));
        assert_eq!(page(0, None, 7, Some(10)), None);
        assert_eq!(page(40, Some(10), 0, None), None, "past the end");
        assert_eq!(
            page_info(50, Some(60), 10, None),
            PageInfo {
                offset: 50,
                returned: 10,
                total: Some(60),
                next_offset: None,
            }
        );
    }

    #[test]
    fn success_returns_structured_content_with_a_json_copy() {
        let result = SearchItemsResult {
            envelope: Envelope::new("Found 3 items"),
            items: vec![],
            page: None,
        };
        let tool_result = success(&result);
        let json = structured_json(&tool_result);
        match tool_result.content.as_slice() {
            [ContentBlock::Text(tc)] => assert_eq!(
                serde_json::from_str::<serde_json::Value>(&tc.text).expect("JSON copy"),
                json,
                "the text copy must equal the structured content"
            ),
            other => panic!("expected one JSON text block, got {other:?}"),
        }
        assert_eq!(json["summary"], "Found 3 items");
        let fields: Vec<&str> = json.as_object().expect("an object").keys().map(String::as_str).collect();
        assert_eq!(fields, ["items", "summary"], "a clean read has no context, warnings or failures: {json}");
    }

    // ===================================================================
    // Task 4.3: Native search remains separate from semantic search
    // ===================================================================
    // zotero_search_items calls only ZoteroReadService::search_items_advanced()
    // which uses the Zotero local API. No Qdrant/semantic-search code is
    // imported or called. The SearchItemsResult type contains only Zotero
    // native types — no embedding or vector references.

    #[tokio::test]
    async fn router_handlers_dispatch_to_driver_services() {
        let api_key = "test-key";
        let mock_server = httpmock::MockServer::start();
        mock_versions_ok(&mock_server, None);
        mock_current_key_ok(&mock_server, api_key);
        mock_versions_ok(&mock_server, Some(api_key));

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

        let write_attachment_mock = mock_server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ATTACH99".parse().expect("valid key"))
                .if_unmodified_since_version(5)
                .zotero_api_key(api_key)
                .zotero_api_version(3)
                .body(&types::ItemPatch {
                    deleted: Some(1),
                    ..Default::default()
                });
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13");
        });
        // The trash writes against the version read from the API written to.
        let attachment_version_mock = mock_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ATTACH99".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&item("ATTACH99", 5, "attachment", "PDF")).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "5");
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
                offset: 0,
                limit: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("search handler should succeed");
        assert_matches_output_schema("zotero_search_items", &search_result);

        let list_collections_result = server
            .zotero_list_collections(Parameters(ListCollectionsParams::default()))
            .await
            .expect("list_collections handler should succeed");
        assert_matches_output_schema("zotero_list_collections", &list_collections_result);

        let get_items_result = server
            .zotero_get_items(Parameters(GetItemsParams {
                item_keys: vec!["ABCD2345".into()],
                include: GetItemsInclude::default(),
            }))
            .await
            .expect("get_items handler should succeed");
        assert_matches_output_schema("zotero_get_items", &get_items_result);

        let write_items_result = server
            .zotero_write_items(Parameters(WriteItemsParams {
                operations: vec![ItemOperation::CreateItem {
                    item: serde_json::json!({"itemType": "book", "title": "Created by router test"}),
                }],
                options: None,
            }))
            .await
            .expect("write_items handler should succeed");
        assert_matches_output_schema("zotero_write_items", &write_items_result);

        let write_attachments_result = server
            .zotero_write_attachments(Parameters(WriteAttachmentsParams {
                operations: vec![AttachmentOperation::TrashAttachment {
                    attachment_key: "ATTACH99".into(),
                }],
                options: None,
            }))
            .await
            .expect("write_attachments handler should succeed");
        assert_matches_output_schema("zotero_write_attachments", &write_attachments_result);

        assert_eq!(search_mock.calls(), 1, "search handler must dispatch to list_items");
        assert_eq!(collections_mock.calls(), 1, "list_collections handler must dispatch to list_collections");
        assert_eq!(get_item_mock.calls(), 1, "get_items handler must dispatch to get_item");
        assert_eq!(write_item_mock.calls(), 1, "write_items handler must dispatch to create_items");
        assert_eq!(attachment_version_mock.calls(), 1, "the trash reads the attachment's version");
        assert_eq!(write_attachment_mock.calls(), 1, "write_attachments handler must trash through patch_item");
    }

    fn read_params(key: &str, part: DocumentPart) -> ReadDocumentParams {
        ReadDocumentParams {
            attachment_key: Some(key.into()),
            part: Some(part),
            section: None,
            pages: None,
            offset: 0,
            uri: None,
        }
    }

    fn pdf_attachment(key: &str, parent: &str) -> types::Item {
        serde_json::from_value(serde_json::json!({
            "key": key, "version": 3,
            "data": {"key": key, "itemType": "attachment", "contentType": "application/pdf", "title": "Full Text PDF",
                "md5": "0123456789ABCDEF0123456789ABCDEF", "parentItem": parent, "creators": [], "tags": [],
                "collections": []}
        }))
        .expect("attachment")
    }

    fn body_text(result: &CallToolResult) -> &str {
        let text = match result.content.as_slice() {
            [ContentBlock::Text(text)] => &text.text,
            other => panic!("expected the part's text as the only block, got {other:?}"),
        };
        assert_eq!(structured_json(result)["document"]["text"], text.as_str(), "structured content carries the text");
        let tool = LaboroServer::tool_router().list_all().into_iter().find(|tool| tool.name == "zotero_read_document");
        let value = result.structured_content.as_ref().expect("structured content");
        assert_eq!(output_errors(&tool.expect("tool exists"), value), Vec::<String>::new());
        text
    }

    #[tokio::test]
    async fn read_document_without_zotero_fulltext_is_graceful_not_error() {
        // Zotero answers 404 from `GET /items/{key}/fulltext` when it has no full text, a normal state.
        let mock_server = httpmock::MockServer::start();
        mock_versions_ok(&mock_server, None);
        let attachment = mock_server.get_item(|when, then| {
            let key = "U7A79KB9".parse().expect("valid key");
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.ok(&pdf_attachment("U7A79KB9", "PARENT01")).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "3");
        });
        let fulltext_not_found = mock_server.get_item_fulltext(|when, then| {
            let key = "U7A79KB9".parse().expect("valid key");
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.not_found();
        });
        let server = LaboroServer::connect_with_policies(
            &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some("test-key")),
            TransportEnablement::all(),
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure should succeed");

        let result = server
            .zotero_read_document(Parameters(read_params("U7A79KB9", DocumentPart::Fulltext)))
            .await
            .expect("a graceful result");

        assert!(result.is_error != Some(true), "{:?}", result.content);
        let json = structured_json(&result);
        assert_eq!(json["document"]["attachment_key"], "U7A79KB9", "full JSON: {json}");
        assert_eq!(json["warnings"].as_array().map(Vec::len), Some(1), "full JSON: {json}");
        assert_eq!((attachment.calls(), fulltext_not_found.calls()), (1, 1));
    }

    #[tokio::test]
    async fn read_document_of_a_regular_item_reads_its_first_pdf_or_reports_none() {
        let mock_server = httpmock::MockServer::start();
        mock_versions_ok(&mock_server, None);
        for (parent, children) in [("DE2W7A4Z", vec![pdf_attachment("PDFKEY22", "DE2W7A4Z")]), ("EKB3IHEJ", vec![])] {
            mock_server.get_item(|when, then| {
                let key = parent.parse().expect("valid key");
                when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
                then.ok(&item(parent, 11, "journalArticle", "A paper"))
                    .into_inner()
                    .header(LAST_MODIFIED_VERSION_HEADER, "11");
            });
            mock_server.list_item_children(|when, then| {
                let key = parent.parse().expect("valid key");
                when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
                then.ok(&children).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11");
            });
        }
        mock_server.get_item_fulltext(|when, then| {
            let key = "PDFKEY22".parse().expect("valid key");
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.not_found();
        });
        let server = LaboroServer::connect_with_policies(
            &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some("test-key")),
            TransportEnablement::all(),
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure should succeed");

        // The PDF has no Zotero full text: a graceful result that names the resolved PDF.
        let read = server
            .zotero_read_document(Parameters(read_params("DE2W7A4Z", DocumentPart::Fulltext)))
            .await
            .expect("the PDF's full text");
        assert_eq!(structured_json(&read)["document"]["attachment_key"], "PDFKEY22");

        let none = server
            .zotero_read_document(Parameters(read_params("EKB3IHEJ", DocumentPart::Fulltext)))
            .await
            .expect("a graceful result");
        assert!(none.is_error != Some(true), "{:?}", none.content);
        let json = structured_json(&none);
        assert!(json["document"].get("attachment_key").is_none(), "full JSON: {json}");
        assert!(json["summary"].as_str().is_some_and(|summary| summary.contains("no PDF")), "full JSON: {json}");
    }

    #[tokio::test]
    async fn read_document_rejects_a_part_without_its_selector_before_reading() {
        let mock_server = httpmock::MockServer::start();
        mock_versions_ok(&mock_server, None);
        let server = LaboroServer::connect_with_policies(
            &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some("test-key")),
            TransportEnablement::all(),
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure should succeed");
        for params in [
            read_params("ATTACH01", DocumentPart::Section),
            read_params("ATTACH01", DocumentPart::Pages),
            ReadDocumentParams {
                pages: Some(PageRange {
                    start: 3,
                    end: Some(2),
                }),
                ..read_params("ATTACH01", DocumentPart::Pages)
            },
            ReadDocumentParams {
                section: Some("2".into()),
                ..read_params("ATTACH01", DocumentPart::Document)
            },
        ] {
            let error = server.zotero_read_document(Parameters(params)).await.expect_err("invalid");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        }
    }

    #[tokio::test]
    async fn collection_scoped_reads_reject_filters_zotero_cannot_apply() {
        let mock_server = httpmock::MockServer::start();
        mock_versions_ok(&mock_server, None);
        let server = LaboroServer::connect_with_policies(
            &config_at_urls(&mock_server.base_url(), &mock_server.base_url(), Some("test-key")),
            TransportEnablement::all(),
            &no_throttle_no_backoff_policies(),
        )
        .await
        .expect("configure should succeed");
        let search = serde_json::from_value(serde_json::json!({
            "query": {"text": "q"},
            "filters": {"collection_key": "COLL0001", "include_trashed": true},
        }))
        .expect("search params");
        let error = server.zotero_search_items(Parameters(search)).await.expect_err("invalid");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        let tags =
            serde_json::from_value(serde_json::json!({"filters": {"prefix": "a", "collection_key": "COLL0001"}}))
                .expect("tag params");
        let error = server.zotero_list_tags(Parameters(tags)).await.expect_err("invalid");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn read_handlers_read_through_the_local_or_the_remote_api() {
        let api_key = "test-key";

        let local_server = httpmock::MockServer::start();
        mock_versions_ok(&local_server, None);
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
                offset: 0,
                limit: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("local read should succeed");
        assert!(local_result.is_error != Some(true), "{:?}", local_result.content);
        assert_eq!(local_search.calls(), 1);

        let remote_server = httpmock::MockServer::start();
        mock_current_key_ok(&remote_server, api_key);
        mock_versions_ok(&remote_server, Some(api_key));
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
                offset: 0,
                limit: None,
                include: SearchInclude::default(),
            }))
            .await
            .expect("remote read should succeed");
        assert!(remote_result.is_error != Some(true), "{:?}", remote_result.content);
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
                offset: 0,
                limit: None,
                include: SearchInclude::default(),
            }))
            .await;

        assert!(result.is_err(), "read handler must return an MCP error when no read backend is available");
    }

    #[tokio::test]
    async fn read_error_from_selected_local_backend_does_not_retry_remote() {
        let api_key = "test-key";

        let local_server = httpmock::MockServer::start();
        mock_versions_ok(&local_server, None);
        let local_search_fail = local_server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("boom").zotero_api_version(3);
            then.into_inner().status(500);
        });

        let remote_server = httpmock::MockServer::start();
        mock_current_key_ok(&remote_server, api_key);
        mock_versions_ok(&remote_server, Some(api_key));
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
                offset: 0,
                limit: None,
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

    /// A standard-tier result (see [`crate::semantic::mineru::outline`]'s tests).
    const STRUCTURED: &[u8] = include_bytes!("../../semantic/mineru/fixtures/standard_structured_content.json");
    const MINERU_MARKDOWN: &str = include_str!("../../semantic/mineru/fixtures/standard_markdown.md");
    const ATTACH_MD5: &str = "A1B2C3D4E5F60718293A4B5C6D7E8F90";

    fn mineru_config() -> MineruConfig {
        MineruConfig {
            url: "http://127.0.0.1:8000".parse().expect("url"),
            api_key_env: None,
            tier: MineruTier::Flash,
            ocr_mode: MineruOcrMode::Auto,
            parse_timeout: crate::semantic::mineru::ParseTimeout {
                per_page: std::time::Duration::from_secs(1),
                minimum: std::time::Duration::from_secs(1),
            },
            poll_interval: std::time::Duration::from_millis(10),
            concurrency: 2,
        }
    }

    /// A local-only server over `mock`, with content resources over `cache_dir`.
    async fn resource_server(mock: &httpmock::MockServer, cache_dir: &std::path::Path) -> LaboroServer {
        mock_versions_ok(mock, None);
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
        .with_documents(DocumentStore::new(cache_dir, &mineru_config()))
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
            ("markdown.md", MINERU_MARKDOWN.as_bytes()),
            ("structured_content.json", STRUCTURED),
            ("images/page_0_image_4.jpg", b"jpg"),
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
        assert!(info.instructions.is_some_and(|text| !text.is_empty()));
        assert!(info.capabilities.resources.is_some() && info.capabilities.tools.is_some());
    }

    /// A searcher over the sample profiles whose Qdrant does not answer.
    fn offline_searcher() -> Searcher {
        let qdrant = crate::semantic::qdrant::QdrantConfig {
            url: "http://127.0.0.1:9".parse().expect("url"),
            rest_url: "http://127.0.0.1:9".parse().expect("url"),
            api_key_env: None,
        };
        let store = crate::semantic::qdrant::QdrantStore::new(&qdrant, "c", None).expect("store");
        Searcher::new(crate::config::sample_profiles(), store, Default::default(), Default::default())
    }

    const UNSET: &str = "rerankers.cohere.api_key_env: environment variable COHERE_KEY is not set";

    #[test]
    fn instructions_list_every_profile_the_default_and_why_one_cannot_run() {
        let searcher = offline_searcher();
        let retrieval = searcher.profiles().retrieval.clone().expect("the sample has profiles");
        let searcher = searcher.with_unavailable([(retrieval.default.clone(), UNSET.to_owned())].into());
        let instructions = resources::instructions(Ok(&searcher), false);
        for name in retrieval.profiles.keys() {
            assert!(instructions.contains(&format!("  - `{name}`")), "{name}: {instructions}");
        }
        let default =
            instructions.lines().find(|line| line.starts_with(&format!("  - `{}` (default): ", retrieval.default)));
        assert!(default.is_some_and(|line| line.contains(UNSET)), "{instructions}");
        assert!(
            resources::instructions(Err("qdrant.api_key_env: environment variable Q is not set"), false)
                .contains("Q is not set")
        );
    }

    #[tokio::test]
    async fn an_unavailable_profile_says_why_before_any_request() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let searcher = offline_searcher();
        let default = searcher.profiles().retrieval.as_ref().expect("profiles").default.clone();
        let server = resource_server(&mock, cache.path())
            .await
            .with_semantic(Ok(searcher.with_unavailable([(default, UNSET.to_owned())].into())));
        let params: SemanticSearchParams =
            serde_json::from_value(serde_json::json!({"query": "attention"})).expect("params");
        let error = server.zotero_semantic_search(Parameters(params)).await.expect_err("unavailable");
        assert!(error.message.contains(UNSET), "the reason, not Qdrant's failure: {}", error.message);
    }

    #[test]
    fn rate_limits_of_the_embedding_endpoint_and_the_reranker_are_recognised() {
        use crate::semantic::embedding::EmbeddingError;
        use crate::semantic::rerank::RerankError;
        let embedding = |status| EmbeddingError::Status {
            status,
            body: String::new(),
            retry_after: None,
        };
        let rerank = |status| RerankError::Status {
            status,
            body: String::new(),
            retry_after: None,
        };
        assert!(SearchError::Embedding(embedding(429)).is_rate_limited());
        assert!(SearchError::Rerank(rerank(429)).is_rate_limited());
        assert!(!SearchError::Rerank(rerank(503)).is_rate_limited());
        assert!(search_failure(&SearchError::Rerank(rerank(429))).message.contains("would have run"));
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

    #[tokio::test]
    async fn documentation_resources_are_markdown_and_unknown_uris_are_not_found() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        for uri in ["laboro://docs/semantic/point-schema", "laboro://docs/semantic/filtering"] {
            let result = server.read_resource_uri(uri).await.expect("reads");
            let (text, mime) = text_of(&result);
            assert_eq!(mime, Some("text/markdown"));
            assert!(!text.is_empty(), "{uri}");
        }
        for uri in ["laboro://nope", "laboro://docs/semantic/other", "laboro://attachments/A/unknown"] {
            let error = server.read_resource_uri(uri).await.expect_err(uri);
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS, "{uri}");
        }
    }

    #[tokio::test]
    async fn facets_check_the_field_and_the_query_before_reading_the_index() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let unconfigured = resource_server(&mock, cache.path()).await;
        let error = unconfigured.read_resource_uri("laboro://search/facets/tags").await.expect_err("no index");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        let server = resource_server(&mock, cache.path()).await.with_semantic(Ok(offline_searcher()));
        for (uri, named) in [
            ("laboro://search/facets/title", "tags"),
            ("laboro://search/facets/journal", "item_type"),
            ("laboro://search/facets/tags?limit=3", "profile"),
            ("laboro://search/facets/tags?profile=nope", "hybrid"),
        ] {
            let error = server.read_resource_uri(uri).await.expect_err(uri);
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS, "{uri}");
            assert!(error.message.contains(named), "{uri}: {}", error.message);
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
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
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
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn document_page_and_image_resources_are_read_from_the_cache() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHAB"));
        publish_cached(cache.path(), "ATTACHAB");

        let document = server.read_resource_uri("laboro://attachments/ATTACHAB/document").await.expect("document");
        let (text, mime) = text_of(&document);
        assert_eq!(mime, Some("text/markdown"));
        let linked = MINERU_MARKDOWN.replace("](images/", "](laboro://attachments/ATTACHAB/images/");
        assert!(linked.starts_with(text.split("\n\n[Cut at").next().unwrap_or_default()), "MinerU's Markdown");
        assert!(text.contains("![](laboro://attachments/ATTACHAB/images/page_0_image_4.jpg)"));

        let page = server.read_resource_uri("laboro://attachments/ATTACHAB/pages/1").await.expect("page");
        let (text, mime) = text_of(&page);
        assert_eq!(mime, Some("text/markdown"));
        assert!(text.starts_with("RESEARCH ARTICLE\n\n# An LED-Based"), "{text:.80}");

        let image =
            server.read_resource_uri("laboro://attachments/ATTACHAB/images/page_0_image_4.jpg").await.expect("image");
        match &image.contents[0] {
            ResourceContents::BlobResourceContents {
                blob,
                mime_type,
                uri,
                ..
            } => {
                assert_eq!(blob, "anBn", "base64 of the entry bytes");
                assert_eq!(mime_type.as_deref(), Some("image/jpeg"));
                assert_eq!(uri, "laboro://attachments/ATTACHAB/images/page_0_image_4.jpg");
            }
            other => panic!("expected blob contents, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_read_tool_reads_any_uri_as_text_or_image_content() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHAB"));
        publish_cached(cache.path(), "ATTACHAB");
        let by_uri = |uri: &str| ReadDocumentParams {
            attachment_key: None,
            part: None,
            section: None,
            pages: None,
            offset: 0,
            uri: Some(uri.to_owned()),
        };

        let page_uri = "laboro://attachments/ATTACHAB/pages/1";
        let read = server.zotero_read_document(Parameters(by_uri(page_uri))).await.expect("page");
        let resource = server.read_resource_uri(page_uri).await.expect("page resource");
        assert_eq!(structured_json(&read)["document"]["uri"], page_uri);
        assert_eq!(body_text(&read), text_of(&resource).0, "the tool returns the resource's text");

        let docs =
            server.zotero_read_document(Parameters(by_uri("laboro://docs/semantic/filtering"))).await.expect("docs");
        assert!(body_text(&docs).contains("must_not"), "{}", body_text(&docs));

        let image = server
            .zotero_read_document(Parameters(by_uri("laboro://attachments/ATTACHAB/images/page_0_image_4.jpg")))
            .await
            .expect("image");
        let images: Vec<_> = image.content.iter().filter_map(|block| block.as_image()).collect();
        assert_eq!(images.len(), 1, "{:?}", image.content);
        assert_eq!((images[0].data.as_str(), images[0].mime_type.as_str()), ("anBn", "image/jpeg"));

        let mixed = ReadDocumentParams {
            attachment_key: Some("ATTACHAB".into()),
            ..by_uri(page_uri)
        };
        let error = server.zotero_read_document(Parameters(mixed)).await.expect_err("both forms");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        let neither = ReadDocumentParams {
            uri: None,
            ..by_uri(page_uri)
        };
        let error = server.zotero_read_document(Parameters(neither)).await.expect_err("neither form");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn concise_hits_leave_out_references_and_page_uris() {
        let hit = crate::semantic::search::hit_from_payload(
            0.5,
            &serde_json::json!({
                "index": {"level": "chunk"},
                "zotero": {"parent_item": {"key": "PARENT01"}, "attachment": {"key": "ATTACHAB"}},
                "chunk": {"pages": [3], "text": "...", "images": ["images/a.png"],
                          "references": [{"kind": "equation", "label": "3", "page": 2, "text": "E = mc^2"}]}
            }),
        )
        .expect("a hit");
        let mut full = vec![hit.clone()];
        trim_hits(&mut full, HitDetail::Full);
        assert_eq!((full[0].references.len(), full[0].resources.len()), (1, 2), "full keeps everything");
        let mut concise = vec![hit];
        trim_hits(&mut concise, HitDetail::Concise);
        assert!(concise[0].references.is_empty());
        assert_eq!(concise[0].resources, ["laboro://attachments/ATTACHAB/images/a.png"]);
    }

    #[tokio::test]
    async fn sections_outline_and_continuations_read_alike_from_resources_and_the_tool() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await.with_max_response_chars(4000);
        mock_item(&mock, attachment("ATTACHAB"));
        mock.get_item_fulltext(|when, then| {
            let key = "ATTACHAB".parse().expect("valid key");
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.not_found();
        });
        publish_cached(cache.path(), "ATTACHAB");

        let outline = server.read_resource_uri("laboro://attachments/ATTACHAB/sections").await.expect("outline");
        let (outline, _) = text_of(&outline);
        assert!(outline.contains("\n  - `6.1` 4.1 Estimation of experimental phase shift — "), "{outline}");
        assert!(outline.contains("Zotero full text (`laboro://attachments/ATTACHAB/fulltext`): none in Zotero"));

        let section = server.read_resource_uri("laboro://attachments/ATTACHAB/sections/6").await.expect("section");
        let (section, _) = text_of(&section);
        assert!(section.starts_with("## 4 Estimation of the experimental parameters"), "{section:.80}");
        assert!(section.contains("- `6.1` 4.1 Estimation"), "lists its subsection");
        let tool = server
            .zotero_read_document(Parameters(ReadDocumentParams {
                section: Some("6".into()),
                ..read_params("ATTACHAB", DocumentPart::Section)
            }))
            .await
            .expect("the tool");
        assert_eq!(body_text(&tool), section, "the tool and the resource return the same text");
        let unknown = server.read_resource_uri("laboro://attachments/ATTACHAB/sections/9.9").await.expect_err("9.9");
        assert!(unknown.message.contains("laboro://attachments/ATTACHAB/sections"), "points at the outline");

        // The document is cut under the limit and continues by offset until it is complete.
        let mut uri = "laboro://attachments/ATTACHAB/document".to_owned();
        let mut reads = Vec::new();
        loop {
            let read = server.read_resource_uri(&uri).await.expect("document");
            let (text, _) = text_of(&read);
            assert!(text.chars().count() <= 4000);
            reads.push(text.to_owned());
            match text.rsplit_once("Continue with `") {
                Some((_, next)) => uri = next.trim_end_matches("`.]").to_owned(),
                None => break,
            }
        }
        assert!(reads.len() > 2, "{} reads", reads.len());
        assert!(uri.starts_with("laboro://attachments/ATTACHAB/document?offset="), "{uri}");
        let offset: usize = uri.rsplit_once('=').and_then(|(_, offset)| offset.parse().ok()).expect("an offset");
        let tool = server
            .zotero_read_document(Parameters(ReadDocumentParams {
                offset,
                ..read_params("ATTACHAB", DocumentPart::Document)
            }))
            .await
            .expect("the tool");
        assert_eq!(structured_json(&tool)["document"]["offset"], offset);
        assert_eq!(body_text(&tool), reads.last().map(String::as_str).unwrap_or_default());
        let past = server.read_resource_uri("laboro://attachments/ATTACHAB/document?offset=999999").await;
        assert_eq!(past.expect_err("past the end").code, ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn chunk_hits_link_the_section_that_holds_them() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        publish_cached(cache.path(), "ATTACHAB");
        let hit = |attachment: &str, headings: &[&str], page: u64| {
            crate::semantic::search::hit_from_payload(
                0.5,
                &serde_json::json!({
                    "index": {"level": "chunk"},
                    "zotero": {"parent_item": {"key": "PARENT01"},
                               "attachment": {"key": attachment, "md5": ATTACH_MD5}},
                    "chunk": {"heading_path": headings, "pages": [page], "text": "..."}
                }),
            )
            .expect("a hit")
        };
        let mut hits = vec![
            hit("ATTACHAB", &["4 Estimation of the experimental parameters and SIM reconstruction"], 5),
            hit(
                "ATTACHAB",
                &[
                    "4 Estimation of the experimental parameters and SIM reconstruction",
                    "4.1 Estimation of experimental phase shift",
                ],
                6,
            ),
            hit("ATTACHAB", &[], 1),
            hit("UNCACHED", &["1 Introduction"], 1),
        ];
        let mut warnings = Vec::new();
        server.link_hits(&mut hits, &mut warnings).await;
        let sections: Vec<Option<&str>> = hits.iter().map(|hit| hit.section.as_deref()).collect();
        assert_eq!(
            sections,
            [
                Some("laboro://attachments/ATTACHAB/sections/6"),
                Some("laboro://attachments/ATTACHAB/sections/6.1"),
                Some("laboro://attachments/ATTACHAB/sections/0"),
                None,
            ]
        );
        assert!(warnings.is_empty(), "{warnings:?}");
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
        assert_eq!(code("laboro://attachments/ATTACHAB/pages/99").await, ErrorCode::INVALID_PARAMS);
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
            assert!(matches!(error.code, ErrorCode::INVALID_PARAMS), "{traversal}: {error:?}");
        }
        assert_eq!(code("laboro://attachments/ATTACHAB/images/../x.png").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/x..png").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/a.svg").await, ErrorCode::INVALID_PARAMS);
        assert_eq!(code("laboro://attachments/ATTACHAB/images/none.png").await, ErrorCode::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn cache_miss_never_extracts_and_suggests_index_sync() {
        let mock = httpmock::MockServer::start();
        let cache = tempfile::tempdir().expect("dir");
        let server = resource_server(&mock, cache.path()).await;
        mock_item(&mock, attachment("ATTACHCD"));
        mock_item(&mock, item("PARENTAB", 1, "book", "Not an attachment"));
        let error = server.read_resource_uri("laboro://attachments/ATTACHCD/pages/1").await.expect_err("miss");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("laboro index sync --item ATTACHCD"), "{}", error.message);
        assert!(!cache.path().join("mineru").exists(), "reading never writes the cache");

        mock.list_item_children(|when, then| {
            let key = "PARENTAB".parse().expect("valid key");
            when.library_type(types::LibraryType::Users).library_id(0).item_key(&key).zotero_api_version(3);
            then.ok(&Vec::<types::Item>::new()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "5");
        });
        let error = server.read_resource_uri("laboro://attachments/PARENTAB/document").await.expect_err("no PDF");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("no PDF"), "{}", error.message);
    }

    #[tokio::test]
    async fn content_resources_need_a_configured_cache() {
        let mock = httpmock::MockServer::start();
        mock_versions_ok(&mock, None);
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

    // --- A server limited to collections ---

    mod scoped {
        use serde_json::{Value, json};

        use super::*;

        /// An item `key` titled `title` in `collections`, or a PDF attachment under `parent`.
        fn library_item(key: &str, title: &str, collections: &[&str], parent: Option<&str>) -> Value {
            let mut item = match parent {
                Some(parent) => pdf_attachment(key, parent),
                None => item(key, 1, "book", title),
            };
            item.data.collections = collections.iter().map(|key| (*key).to_owned()).collect();
            serde_json::to_value(item).expect("item")
        }

        fn get<'a>(mock: &'a httpmock::MockServer, path: &str, body: Value) -> httpmock::Mock<'a> {
            let path = format!("/users/0{path}");
            mock.mock(|when, then| {
                when.method(httpmock::Method::GET).path(path);
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").json_body(body);
            })
        }

        /// Thesis (THES2222) > Chapter 2 (CHAP2222), and Other (ELSE2222). HERE2222 is in Thesis with
        /// its PDF HERE4444, HERE3333 in Chapter 2 and Other, AWAY2222 in Other with its PDF
        /// AWAY3333. The server is limited to Thesis.
        async fn thesis_server(mock: &httpmock::MockServer) -> LaboroServer {
            let collection = |key: &str, name: &str, parent: Value| json!({"key": key, "version": 1, "data": {"key": key, "name": name, "parentCollection": parent}});
            get(
                mock,
                "/collections",
                json!([
                    collection("THES2222", "Thesis", json!(false)),
                    collection("CHAP2222", "Chapter 2", json!("THES2222")),
                    collection("ELSE2222", "Other", json!(false)),
                ]),
            );
            for (key, title, collections, parent) in [
                ("HERE2222", "Beta", &["THES2222"][..], None),
                ("HERE3333", "Alpha", &["CHAP2222", "ELSE2222"][..], None),
                ("AWAY2222", "Gamma", &["ELSE2222"][..], None),
                ("HERE4444", "", &[][..], Some("HERE2222")),
                ("AWAY3333", "", &[][..], Some("AWAY2222")),
            ] {
                get(mock, &format!("/items/{key}"), library_item(key, title, collections, parent));
                get(mock, &format!("/items/{key}/children"), json!([]));
            }
            web_only_server(mock).await.scoped(&["Thesis".to_owned()]).await.expect("scoped")
        }

        fn search(offset: u64) -> Parameters<SearchItemsParams> {
            Parameters(
                serde_json::from_value(
                    json!({"query": {"text": "paper"}, "sort": {"field": "title", "direction": "asc"}, "limit": 1,
                                              "offset": offset}),
                )
                .expect("params"),
            )
        }

        #[tokio::test]
        async fn a_search_merges_the_collections_of_the_scope_and_pages_them() {
            let mock = httpmock::MockServer::start();
            let server = thesis_server(&mock).await;
            let inside = |key: &str, title: &str, collections: &[&str]| library_item(key, title, collections, None);
            get(&mock, "/collections/THES2222/items", json!([inside("HERE2222", "Beta", &["THES2222"])]));
            get(
                &mock,
                "/collections/CHAP2222/items",
                json!([
                    inside("HERE3333", "Alpha", &["CHAP2222", "ELSE2222"]),
                    inside("HERE2222", "Beta", &["THES2222"])
                ]),
            );
            let library = get(&mock, "/items", json!([library_item("AWAY2222", "Gamma", &["ELSE2222"], None)]));

            let first = structured_json(&server.zotero_search_items(search(0)).await.expect("first page"));
            assert_eq!(first["items"][0]["key"], "HERE3333");
            assert_eq!(
                first["items"][0]["collections"],
                json!([{"key": "CHAP2222", "name": "Chapter 2"}]),
                "Other is outside the scope"
            );
            assert_eq!((first["page"]["total"].clone(), first["page"]["next_offset"].clone()), (json!(2), json!(1)));
            let second = structured_json(&server.zotero_search_items(search(1)).await.expect("second page"));
            assert_eq!(second["items"][0]["key"], "HERE2222");
            assert!(second["page"].get("next_offset").is_none());
            assert_eq!(library.calls(), 0, "the library is never searched as a whole");

            let other: SearchItemsParams =
                serde_json::from_value(json!({"query": {"text": "paper"}, "filters": {"collection_key": "ELSE2222"}}))
                    .expect("params");
            let error = server.zotero_search_items(Parameters(other)).await.expect_err("outside");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        }

        #[tokio::test]
        async fn items_collections_and_documents_outside_the_scope_are_not_found() {
            let mock = httpmock::MockServer::start();
            let server = thesis_server(&mock).await;
            let read = server
                .zotero_get_items(Parameters(GetItemsParams {
                    item_keys: vec!["HERE2222".into(), "AWAY2222".into(), "AWAY3333".into(), "HERE4444".into()],
                    include: GetItemsInclude::default(),
                }))
                .await
                .expect("reads");
            let json = structured_json(&read);
            let keys = |field: &str, key: &str| -> Vec<Value> {
                json[field].as_array().expect("array").iter().map(|entry| entry[key].clone()).collect()
            };
            assert_eq!(keys("items", "key"), [json!("HERE2222"), json!("HERE4444")]);
            assert_eq!(keys("partial_failures", "target"), [json!("AWAY2222"), json!("AWAY3333")]);
            assert!(json.get("warnings").is_none(), "{json}");

            let error = server
                .zotero_read_document(Parameters(read_params("AWAY3333", DocumentPart::Fulltext)))
                .await
                .expect_err("outside");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            let error = server.read_resource_uri("laboro://items/AWAY2222/abstract").await.expect_err("outside");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);

            let tree = structured_json(
                &server.zotero_list_collections(Parameters(ListCollectionsParams::default())).await.expect("tree"),
            );
            assert_eq!(tree["collections"].as_array().map(Vec::len), Some(1));
            assert_eq!(tree["collections"][0]["key"], "THES2222");
            assert_eq!(tree["collections"][0]["children"][0]["key"], "CHAP2222");
            let other = ListCollectionsParams {
                parent: Some("ELSE2222".into()),
                ..ListCollectionsParams::default()
            };
            assert!(server.zotero_list_collections(Parameters(other)).await.is_err());
        }

        #[tokio::test]
        async fn tags_are_those_of_the_scoped_collections() {
            let mock = httpmock::MockServer::start();
            let server = thesis_server(&mock).await;
            get(&mock, "/collections/THES2222/items/tags", json!([{"tag": "optics"}, {"tag": "Lasers"}]));
            get(&mock, "/collections/CHAP2222/items/tags", json!([{"tag": "optics"}, {"tag": "microscopy"}]));
            let library = get(&mock, "/tags", json!([{"tag": "elsewhere"}]));
            let params: ListTagsParams = serde_json::from_value(json!({"filters": {"prefix": "l"}})).expect("params");
            let tags = structured_json(&server.zotero_list_tags(Parameters(params)).await.expect("tags"));
            assert_eq!(tags["tags"], json!([{"tag": "Lasers"}]));
            let all = structured_json(
                &server
                    .zotero_list_tags(Parameters(serde_json::from_value(json!({})).expect("params")))
                    .await
                    .expect("tags"),
            );
            assert_eq!(all["tags"], json!([{"tag": "Lasers"}, {"tag": "microscopy"}, {"tag": "optics"}]));
            assert_eq!(library.calls(), 0);
        }

        /// The local API answers `/collections/<key>/tags` with 404, so a collection's tags come
        /// from `/collections/<key>/items/tags`, unscoped too.
        #[tokio::test]
        async fn an_unscoped_collection_lists_the_tags_of_its_items() {
            let mock = httpmock::MockServer::start();
            let server = web_only_server(&mock).await;
            let items = get(&mock, "/collections/ELSE2222/items/tags", json!([{"tag": "optics"}]));
            let params: ListTagsParams =
                serde_json::from_value(json!({"filters": {"collection_key": "ELSE2222"}})).expect("params");
            let tags = structured_json(&server.zotero_list_tags(Parameters(params)).await.expect("tags"));
            assert_eq!(tags["tags"], json!([{"tag": "optics"}]));
            items.assert();
        }

        #[tokio::test]
        async fn semantic_hits_are_checked_against_current_membership() {
            let mock = httpmock::MockServer::start();
            let server = thesis_server(&mock).await;
            mock.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "HERE3333,AWAY2222");
                then.status(200).json_body(json!([
                    library_item("HERE3333", "Alpha", &["CHAP2222"], None),
                    library_item("AWAY2222", "Gamma", &["ELSE2222"], None)
                ]));
            });
            let set = server.scope_set().await.expect("scope").expect("scoped");
            let held = set.held(&server.read_service().expect("reads"), &["HERE3333".into(), "AWAY2222".into()]).await;
            assert_eq!(held.expect("held"), ["HERE3333".to_owned()].into());
        }

        fn writes(operations: Value) -> Parameters<WriteItemsParams> {
            Parameters(serde_json::from_value(json!({"operations": operations})).expect("params"))
        }

        #[tokio::test]
        async fn writes_stay_in_the_scope_and_new_objects_are_filed_into_it() {
            let mock = httpmock::MockServer::start();
            let server = thesis_server(&mock).await;
            let created = mock.mock(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/users/0/items")
                    .body_includes(r#""collections":["THES2222"]"#);
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "10").json_body(json!({
                    "successful": {}, "success": {"0": "NEWKEY22"}, "unchanged": {}, "failed": {}
                }));
            });
            // A membership change keeps the item's collections outside the scope.
            let moved = mock.mock(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/users/0/items/HERE3333")
                    .json_body_includes(r#"{"collections": ["ELSE2222", "THES2222"]}"#);
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "11");
            });
            let outside = mock.mock(|when, then| {
                when.method(httpmock::Method::PATCH).path("/users/0/items/AWAY2222");
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "12");
            });
            let result = structured_json(
                &server
                    .zotero_write_items(writes(json!([
                        {"op": "create_item", "item": {"itemType": "book", "title": "New"}},
                        {"op": "update_collections", "item_key": "HERE3333",
                         "add": ["THES2222"], "remove": ["CHAP2222"]},
                        {"op": "patch_item", "item_key": "AWAY2222",
                         "changes": {"fields": {"title": "Edited"}}},
                        {"op": "update_collections", "item_key": "HERE2222", "set": []},
                        {"op": "create_item",
                         "item": {"itemType": "book", "title": "Elsewhere", "collections": ["ELSE2222"]}}
                    ])))
                    .await
                    .expect("written"),
            );
            let statuses: Vec<&str> =
                result["results"].as_array().expect("results").iter().filter_map(|r| r["status"].as_str()).collect();
            assert_eq!(statuses, ["success", "success", "error", "error", "error"], "{result}");
            assert!(result["partial_failures"][0]["message"].as_str().is_some_and(|message| message.contains("404")));
            assert_eq!((created.calls(), moved.calls(), outside.calls()), (1, 1, 0));

            let collections = mock.mock(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/users/0/collections")
                    .body_includes(r#""parentCollection":"THES2222""#);
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "13").json_body(json!({
                    "successful": {}, "success": {"0": "NEWKEY33"}, "unchanged": {}, "failed": {}
                }));
            });
            let trashed = mock.mock(|when, then| {
                when.method(httpmock::Method::DELETE).path("/users/0/collections/THES2222");
                then.status(204);
            });
            let params: WriteCollectionsParams = serde_json::from_value(json!({"operations": [
                {"op": "create_collection", "name": "Chapter 3"},
                {"op": "trash_collection", "collection_key": "THES2222"},
                {"op": "rename_collection", "collection_key": "ELSE2222", "name": "Mine"}
            ]}))
            .expect("params");
            let result = structured_json(&server.zotero_write_collections(Parameters(params)).await.expect("written"));
            let statuses: Vec<&str> =
                result["results"].as_array().expect("results").iter().filter_map(|r| r["status"].as_str()).collect();
            assert_eq!(statuses, ["success", "error", "error"], "{result}");
            assert_eq!((collections.calls(), trashed.calls()), (1, 0));
        }

        #[tokio::test]
        async fn a_scoped_server_says_so_in_its_instructions() {
            let mock = httpmock::MockServer::start();
            let scoped = ServerHandler::get_info(&thesis_server(&mock).await).instructions.expect("instructions");
            assert!(scoped.contains(resources::INSTRUCTIONS_SCOPE));
            let library = ServerHandler::get_info(&web_only_server(&httpmock::MockServer::start()).await);
            assert!(!library.instructions.expect("instructions").contains(resources::INSTRUCTIONS_SCOPE));
        }

        #[tokio::test]
        async fn an_unknown_collection_fails_the_start() {
            let mock = httpmock::MockServer::start();
            get(&mock, "/collections", json!([]));
            let error = web_only_server(&mock).await.scoped(&["Nope".to_owned()]).await.err().expect("unknown");
            assert!(format!("{error:#}").contains("\"Nope\""), "{error:#}");
        }
    }

    // --- Metadata translation tools ---

    mod translation {
        use std::path::Path;

        use serde_json::{Value, json};

        use super::*;
        use crate::zotero::translation::TranslatorConfig;
        use crate::zotero::translation::cache::TranslationCache;
        use crate::zotero::translation::convert::tests::{SCHEMA, fixture};
        use crate::zotero::translation::operation::{
            Decision, EnrichRequest, EnrichResult, EnrichStatus, EnrichTarget, Review, Selection,
        };

        const API_KEY: &str = "test-key";

        /// A server over one mock Zotero (local and web), a mock translator and a cache directory.
        async fn translation_server(
            zotero: &httpmock::MockServer,
            translator: &httpmock::MockServer,
            cache: &Path,
        ) -> LaboroServer {
            mock_versions_ok(zotero, None);
            mock_current_key_ok(zotero, API_KEY);
            mock_versions_ok(zotero, Some(API_KEY));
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
            assert!(preview.get("context").is_none(), "a preview has no write context: {preview}");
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
        async fn a_scoped_lookup_files_into_the_scope_and_keeps_duplicates_outside_it_unnamed() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            zotero.mock(|when, then| {
                when.method(httpmock::Method::GET).path("/users/0/collections");
                then.status(200).json_body(json!([{"key": "THES2222", "version": 1,
                    "data": {"key": "THES2222", "name": "Thesis", "parentCollection": false}}]));
            });
            let server = translation_server(&zotero, &translator, cache.path())
                .await
                .scoped(&["Thesis".to_owned()])
                .await
                .expect("scoped");
            translates(&translator, "10.2307/4486062", "doi");
            let request = |add: bool| {
                Parameters(LookupIdentifierParams {
                    collections: Vec::new(),
                    ..lookup(&["10.2307/4486062"], add).0
                })
            };
            let mut search = library_search(&zotero, Vec::new());
            let preview = structured_json(&server.zotero_lookup_identifier(request(false)).await.expect("preview"));
            assert_eq!(preview["results"][0]["item"]["collections"], json!(["THES2222"]));
            search.delete();

            library_search(
                &zotero,
                vec![library_item(json!({"key": "AWAY2222", "version": 3, "itemType": "journalArticle",
                                         "title": "Other", "DOI": "10.2307/4486062", "collections": ["ELSE2222"]}))],
            );
            let create = zotero.create_items(|when, then| {
                when.library_type(types::LibraryType::Users).library_id(0);
                then.ok(&types::MultiWriteResponse::default());
            });
            let result = structured_json(&server.zotero_lookup_identifier(request(true)).await.expect("add"));
            assert_eq!(result["results"][0]["status"], "duplicate");
            assert!(result["results"][0].get("key").is_none(), "{result}");
            assert_eq!(create.calls(), 0);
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
            thin(zotero, "ABCD2345", 7, json!({}));
        }

        /// A `journalArticle` with the DOI of the `doi` fixture, a date and one creator, plus
        /// `fields`.
        fn thin(zotero: &httpmock::MockServer, key: &str, version: i64, fields: Value) {
            let mut data = json!({"key": key, "version": version, "itemType": "journalArticle",
                                  "title": "Can History Be Open Source? Wikipedia and the Future of the Past",
                                  "DOI": "10.2307/4486062", "date": "2006",
                                  "creators": [{"creatorType": "author", "firstName": "R.", "lastName": "Rosenzweig"}]});
            data.as_object_mut().expect("object").extend(fields.as_object().expect("object").clone());
            let item = library_item(data);
            zotero.get_item(|when, then| {
                when.library_type(types::LibraryType::Users)
                    .library_id(0)
                    .item_key(&key.parse().expect("valid key"))
                    .zotero_api_version(3);
                then.ok(&item).into_inner().header(LAST_MODIFIED_VERSION_HEADER, version.to_string());
            });
        }

        /// A patch of `key` at `version` with exactly `body`.
        fn patches_with<'a>(
            zotero: &'a httpmock::MockServer,
            key: &str,
            version: i64,
            body: Value,
        ) -> httpmock::Mock<'a> {
            let path = format!("/users/0/items/{key}");
            zotero.mock(move |when, then| {
                when.method(httpmock::Method::PATCH)
                    .path(path)
                    .header("if-unmodified-since-version", version.to_string())
                    .json_body(body);
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, (version + 1).to_string());
            })
        }

        /// Enriches `keys` with `--apply` and a review that answers with `decide`; the results and
        /// the keys the review was told were done.
        async fn reviewed(
            server: &LaboroServer,
            keys: &[&str],
            decide: &(dyn Fn(&EnrichResult, usize) -> Decision + Sync),
        ) -> (Vec<EnrichResult>, Vec<Option<String>>) {
            let request = EnrichRequest {
                targets: keys
                    .iter()
                    .map(|key| EnrichTarget {
                        item: Some(ItemSelector::Key((*key).to_owned())),
                        identifier: None,
                        label: (*key).to_owned(),
                    })
                    .collect(),
                apply: true,
                ..EnrichRequest::default()
            };
            let reviewed = std::sync::Mutex::new(Vec::new());
            let done = |result: &EnrichResult| reviewed.lock().expect("lock").push(result.key.clone());
            let review = Review {
                decide,
                done: &done,
            };
            let translator = server.translator().expect("translator");
            let catalog = server.item_types().await.expect("schema");
            let report = operation::enrich(&server.driver, translator, catalog, &request, Some(&review), &|_| {})
                .await
                .expect("enrich");
            (report.results, reviewed.into_inner().expect("lock"))
        }

        fn selection(fills: &[&str], overwrites: &[&str]) -> Decision {
            Decision::Apply(Selection {
                fills: fills.iter().map(|field| (*field).to_owned()).collect(),
                overwrites: overwrites.iter().map(|field| (*field).to_owned()).collect(),
                pdf: false,
            })
        }

        #[tokio::test]
        async fn a_review_writes_only_the_selected_fills_and_overwrites_the_selected_conflict() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            translates(&translator, "10.2307/4486062", "doi");
            thin_article(&zotero);
            let patch = patches_with(&zotero, "ABCD2345", 7, json!({"pages": "117-146", "date": "2006-06-01"}));

            let (results, _) = reviewed(&server, &["ABCD2345"], &|_, _| selection(&["pages"], &["date"])).await;
            assert_eq!(patch.calls(), 1);
            assert_eq!(results[0].status, EnrichStatus::Filled);
            assert_eq!(results[0].filled.keys().collect::<Vec<_>>(), ["date", "pages"]);
            assert!(results[0].conflicts.iter().all(|conflict| conflict.field != "date"), "date was overwritten");
        }

        #[tokio::test]
        async fn a_skipped_item_is_declined_and_a_stop_declines_the_rest() {
            let (zotero, translator) = (httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = translation_server(&zotero, &translator, cache.path()).await;
            translates(&translator, "10.2307/4486062", "doi");
            let keys = ["ABCD2345", "BCDE3456", "CDEF4567", "DEFG5678"];
            for key in keys {
                thin(&zotero, key, 7, json!({}));
            }
            let any_patch = zotero.mock(|when, then| {
                when.method(httpmock::Method::PATCH);
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "8");
            });

            // Apply the first, skip the second, stop at the third.
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let left = std::sync::Mutex::new(Vec::new());
            let decide = |_: &EnrichResult, items_left: usize| {
                left.lock().expect("lock").push(items_left);
                match asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                    0 => selection(&["pages"], &[]),
                    1 => Decision::Skip,
                    _ => Decision::Stop,
                }
            };
            let (results, done) = reviewed(&server, &keys, &decide).await;
            let statuses: Vec<_> = results.iter().map(|result| result.status).collect();
            assert_eq!(
                statuses,
                [EnrichStatus::Filled, EnrichStatus::Declined, EnrichStatus::Declined, EnrichStatus::Declined]
            );
            assert_eq!(asked.into_inner(), 3, "nothing is asked after a stop");
            assert_eq!(left.into_inner().expect("lock"), [4, 3, 2], "each item is told how many are left");
            assert_eq!(done, [Some("ABCD2345".to_owned()), Some("BCDE3456".to_owned())], "applied and skipped");
            assert_eq!(any_patch.calls(), 1, "only the applied item is written");
            assert!(results.iter().all(|result| !result.is_failure()));
        }

        #[tokio::test]
        async fn a_web_writers_replan_keeps_the_selection() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            let server = local_and_web_server(&local, &web, &translator, cache.path(), None).await;
            translates(&translator, "10.2307/4486062", "doi");
            thin_article(&local);
            // Since the local read, the web copy got pages and the translated date.
            thin(&web, "ABCD2345", 2200, json!({"pages": "1-2", "date": "2006-06-01"}));
            let patch = patches_with(&web, "ABCD2345", 2200, json!({"volume": "93"}));

            let (results, _) =
                reviewed(&server, &["ABCD2345"], &|_, _| selection(&["volume", "pages"], &["date"])).await;
            assert_eq!(patch.calls(), 1, "only the selected fill that is still empty is written");
            assert_eq!(results[0].status, EnrichStatus::Filled);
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
            mock_current_key_ok(web, API_KEY);
            mock_versions_ok(web, Some(API_KEY));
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

        fn patch_title() -> Parameters<WriteItemsParams> {
            Parameters(
                serde_json::from_value(json!({"operations": [{
                    "op": "patch_item", "item_key": "ABCD2345", "changes": {"fields": {"title": "New"}}
                }]}))
                .expect("params"),
            )
        }

        /// The item as `zotero` reads it, at `version`.
        fn reads_at(zotero: &httpmock::MockServer, version: i64) -> httpmock::Mock<'_> {
            let body = serde_json::to_value(item("ABCD2345", version, "book", "Old")).expect("item");
            zotero.mock(move |when, then| {
                when.method(httpmock::Method::GET).path("/users/0/items/ABCD2345");
                then.status(200).header(LAST_MODIFIED_VERSION_HEADER, version.to_string()).json_body(body);
            })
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
        async fn core_write_tools_write_locally_against_the_local_version() {
            let (local, web, translator) =
                (httpmock::MockServer::start(), httpmock::MockServer::start(), httpmock::MockServer::start());
            let cache = tempfile::tempdir().expect("dir");
            store_key(cache.path());
            let server = local_and_web_server(&local, &web, &translator, cache.path(), Some("srv1")).await;
            let web_patch = patches(&web, 204, "2200");
            let mut local_read = reads_at(&local, 7);
            let mut local_patch = local.mock(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/users/0/items/ABCD2345")
                    .header("zotero-server-id", "srv1")
                    .header("zotero-api-key", "local-key")
                    .header("if-unmodified-since-version", "7");
                then.status(204).header(LAST_MODIFIED_VERSION_HEADER, "8");
            });
            let written = structured_json(&server.zotero_write_items(patch_title()).await.expect("written"));
            assert_eq!(written["context"]["source"], "local-api");
            assert_eq!(written["results"][0]["new_version"], 8);
            local_patch.delete();
            local_read.delete();

            // An item changed between the read and the write conflicts, and is not retried elsewhere.
            reads_at(&local, 8);
            patches(&local, 412, "9");
            let conflict = structured_json(&server.zotero_write_items(patch_title()).await.expect("conflict"));
            assert_eq!(conflict["context"]["source"], "local-api");
            assert_eq!(conflict["results"][0]["status"], "conflict");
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
            reads_at(&web, 2199);
            let written = structured_json(&server.zotero_write_items(patch_title()).await.expect("written"));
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
            let error = server.zotero_write_items(patch_title()).await.expect_err("denied");
            for named in ["denied", "--write-backend web", "laboro mcp", "write_backend = \"web\""] {
                assert!(error.message.contains(named), "{named}: {}", error.message);
            }
            assert_eq!(web_patch.calls(), 0);

            // A dry run never asks Zotero and names the backend it would use.
            let dry: Parameters<WriteItemsParams> = Parameters(
                serde_json::from_value(json!({"operations": [{"op": "trash_item", "item_key": "ABCD2345"}],
                    "options": {"dry_run": true}}))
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
