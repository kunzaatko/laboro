//! Generic Zotero service shell shared by read and write workflows.

use progenitor_client::{Error as ProgenitorError, ResponseValue};
use std::future::Future;
use std::num::NonZeroU64;

use crate::zotero::client::RequestClass;
use crate::zotero::contracts::{
    AttachmentOperation, AttachmentSelectionMode, CollectionOperation, FulltextMode, ItemBundle, ItemOperation,
    ReadError, VersionedResponse, WriteError, WriteOptions, WriteOutcome, WriteOutcomeStatus, WriteResult,
};
use crate::zotero::driver::{ReadCapable, TransportClient, WriteCapable};
use crate::zotero::generated::zotero_web::{self, types};
use crate::zotero::indexing_source::{LibraryType, ServerId};
use crate::zotero::{
    config::ZoteroConfig,
    transport::{ZoteroApiError, extract_total_results, extract_version},
};

/// Most objects one write request may carry (the web and the local API alike).
pub(crate) const MAX_WRITE_OBJECTS: usize = 50;

/// Default page size when the caller does not specify a limit.
pub(crate) const DEFAULT_PAGE_SIZE: usize = 50;

/// Maximum page size allowed by the Zotero API.
pub(crate) const MAX_PAGE_SIZE: usize = 100;

use crate::zotero::contracts::{CollectionListParams, SearchParams, TagListParams};

/// A generic Zotero service backed by a typed transport client.
///
/// `TClient` is a [`LocalClient`][crate::zotero::driver::LocalClient]
/// or [`RemoteClient`][crate::zotero::driver::RemoteClient],
/// whose capability traits bound which methods are visible on this instance.
#[derive(Clone)]
pub struct ZoteroService<TClient> {
    /// The typed transport client through which all requests execute.
    pub(crate) client: TClient,
    /// Active library type.
    pub(crate) library_type: LibraryType,
    /// Active library ID.
    pub(crate) library_id: i64,
    /// API key for endpoints that require one (remote). Empty for local.
    pub(crate) api_key: Option<String>,
}

impl<TClient> ZoteroService<TClient> {
    /// Constructs a service shell for the given client and active library identity.
    pub(crate) fn new(client: TClient, config: &ZoteroConfig, library_id: i64) -> Self {
        Self {
            client,
            library_type: config.library.library_type,
            library_id,
            api_key: config.api_key().map(|s| s.to_owned()),
        }
    }

    /// Converts a generated response value into a [`VersionedResponse`],
    /// extracting the Zotero library version and total-results headers.
    pub(crate) fn versioned<T>(rv: zotero_web::ResponseValue<T>) -> VersionedResponse<T> {
        let library_version = extract_version(rv.headers());
        let total_results = extract_total_results(rv.headers());
        let server_id = crate::zotero::transport::server_id_from(rv.headers()).map(ServerId);
        let data = rv.into_inner();
        VersionedResponse {
            data,
            library_version,
            total_results,
            server_id,
        }
    }

    /// Like [`Self::versioned`], but unwraps the JSON-array variant of a
    /// `listItems` response into `Vec<Item>`.
    ///
    /// Curated read paths never request `format=versions`, so the
    /// versions-map variant of the generated `ItemsResponse` is an unexpected
    /// response shape and surfaces as an API error.
    pub(crate) fn versioned_items(
        rv: zotero_web::ResponseValue<types::ItemsResponse>,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let VersionedResponse {
            data,
            library_version,
            total_results,
            server_id,
        } = Self::versioned(rv);
        let items = match data {
            types::ItemsResponse::ItemArray(items) => items,
            types::ItemsResponse::VersionMap(_) => {
                return Err(ReadError::from(ZoteroApiError::Api {
                    status: 200,
                    message: "item list read unexpectedly returned a versions map".to_owned(),
                }));
            }
        };
        Ok(VersionedResponse {
            data: items,
            library_version,
            total_results,
            server_id,
        })
    }

    /// Like [`Self::versioned`], but unwraps the JSON-array variant of a
    /// `listCollections` response into `Vec<Collection>`.
    ///
    /// Curated read paths never request `format=versions`, so the
    /// versions-map variant of the generated `CollectionsResponse` is an
    /// unexpected response shape and surfaces as an API error.
    pub(crate) fn versioned_collections(
        rv: zotero_web::ResponseValue<types::CollectionsResponse>,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let VersionedResponse {
            data,
            library_version,
            total_results,
            server_id,
        } = Self::versioned(rv);
        let collections = match data {
            types::CollectionsResponse::CollectionArray(collections) => collections,
            types::CollectionsResponse::VersionMap(_) => {
                return Err(ReadError::from(ZoteroApiError::Api {
                    status: 200,
                    message: "collection list read unexpectedly returned a versions map".to_owned(),
                }));
            }
        };
        Ok(VersionedResponse {
            data: collections,
            library_version,
            total_results,
            server_id,
        })
    }
}

/// Per-attempt request context handed to the builder closure of [`ZoteroService::call`]
/// and [`ZoteroService::write_call`]: the SDK client, the active library identity, and the
/// API key (empty for local transports).
#[derive(Clone)]
struct Req {
    sdk: zotero_web::Client,
    lt: types::LibraryType,
    id: i64,
    api_key: String,
}

/// Converts a caller-supplied key into the generated SDK's validated key type.
fn key<K: for<'a> TryFrom<&'a str>>(key: &str) -> Result<K, ZoteroApiError> {
    K::try_from(key).map_err(|_| ZoteroApiError::Config(format!("invalid Zotero key: {key}")))
}

/// Clamps the requested page size and decodes the cursor into a `(limit, start)` pair.
fn page(limit: Option<usize>, cursor: Option<&str>) -> Result<(NonZeroU64, u64), ReadError> {
    let limit = limit.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
    Ok((NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN), decode_cursor(cursor)?))
}

impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient,
{
    /// The shared execution-gateway client for this service's transport.
    pub(crate) fn gateway(&self) -> &crate::zotero::client::Client {
        self.client.inner()
    }

    /// Executes one generated-SDK request through the gateway. `build` receives a fresh [`Req`] on
    /// every attempt and returns the request future.
    #[allow(clippy::result_large_err)]
    async fn raw_call<T, Fut>(
        &self,
        class: RequestClass,
        build: impl Fn(Req) -> Fut,
    ) -> Result<ResponseValue<T>, ProgenitorError<()>>
    where
        Fut: Future<Output = Result<ResponseValue<T>, ProgenitorError<()>>>,
    {
        let mut req = Req {
            sdk: self.gateway().sdk().clone(),
            lt: types::LibraryType::from(self.library_type),
            id: self.library_id,
            api_key: self.api_key.clone().unwrap_or_default(),
        };
        let Some(auth) = self.client.local_auth() else {
            return self.gateway().execute(class, move || build(req.clone())).await;
        };
        // A local write session: its current key, and after a 401 (revoked or consumed) one new key
        // and one resend of this request. A refused key ends here; nothing goes to the web API.
        req.api_key = auth.key().await;
        let first = self.gateway().execute(class, || build(req.clone())).await;
        match first {
            Err(error) if error.status().is_some_and(|status| status.as_u16() == 401) => {
                // Boxed: renewing sends the authorization request through this method again.
                let renewed = Box::pin(auth.renew(&req.api_key)).await;
                req.api_key = renewed.map_err(|refused| ProgenitorError::Custom(refused.to_string()))?;
                self.gateway().execute(class, move || build(req.clone())).await
            }
            other => other,
        }
    }

    /// [`Self::raw_call`] for reads: transport/API failures map to [`ZoteroApiError`].
    async fn call<T, Fut>(
        &self,
        class: RequestClass,
        build: impl Fn(Req) -> Fut,
    ) -> Result<ResponseValue<T>, ZoteroApiError>
    where
        Fut: Future<Output = Result<ResponseValue<T>, ProgenitorError<()>>>,
    {
        self.raw_call(class, build).await.map_err(map_progenitor_error)
    }

    /// [`Self::raw_call`] for a create (`POST` of new objects), retried after `429`, or `503` with
    /// `Retry-After` (`RequestClass::create`). With a write token (`tokened`) a `412` means Zotero
    /// already processed a request with that token; with a library version it is a conflict.
    async fn create_call<T, Fut>(
        &self,
        placeholder: &str,
        library_version: Option<i64>,
        tokened: bool,
        build: impl Fn(Req) -> Fut,
    ) -> Result<ResponseValue<T>, WriteError>
    where
        Fut: Future<Output = Result<ResponseValue<T>, ProgenitorError<()>>>,
    {
        self.raw_call(RequestClass::create(), build).await.map_err(|e| {
            if tokened && e.status().is_some_and(|status| status.as_u16() == 412) {
                return WriteError::Api {
                    status: 412,
                    message: "already written: Zotero has processed a create with this write token; re-read the \
                              library before retrying"
                        .into(),
                };
            }
            map_write_error(e, placeholder, library_version.unwrap_or(0))
        })
    }

    /// [`Self::raw_call`] for writes: a 412 maps to [`WriteError::Conflict`] for `item_key`.
    async fn write_call<T, Fut>(
        &self,
        class: RequestClass,
        item_key: &str,
        expected_version: i64,
        build: impl Fn(Req) -> Fut,
    ) -> Result<ResponseValue<T>, WriteError>
    where
        Fut: Future<Output = Result<ResponseValue<T>, ProgenitorError<()>>>,
    {
        self.raw_call(class, build).await.map_err(|e| map_write_error(e, item_key, expected_version))
    }
}

/// The local API's own requests (Zotero 10): its server ID and write authorization.
impl ZoteroService<crate::zotero::driver::LocalClient> {
    /// The `Zotero-Server-ID` the local API reports (on a one-item read); `None` when the running
    /// Zotero sends none, which means it has no local write API.
    pub(crate) async fn local_server_id(&self) -> Result<Option<String>, ReadError> {
        let rv = self
            .call(RequestClass::get(), |r| async move {
                r.sdk
                    .list_top_items()
                    .library_type(r.lt)
                    .library_id(r.id)
                    .limit(NonZeroU64::MIN)
                    .format(types::OutputFormat::Json)
                    .zotero_api_version(3)
                    .send()
                    .await
            })
            .await?;
        Ok(crate::zotero::transport::server_id_from(rv.headers()))
    }
}

impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient,
{
    /// Asks the local API for a write key (`POST /api/local/authorize`). Zotero answers once the
    /// user decides in its dialog, so the transport's timeout must allow for that; a denial is
    /// HTTP 403.
    pub(crate) async fn authorize_local_writes(
        &self,
        app_name: &str,
        server_id: &str,
    ) -> Result<types::LocalApiKeyGrant, ZoteroApiError> {
        let body = types::LocalAuthorizeRequest {
            app_name: app_name.to_owned(),
        };
        let rv = self
            .call(RequestClass::post().with_dialog(), |r| {
                let body = body.clone();
                async move {
                    r.sdk
                        .authorize_local_writes()
                        .zotero_api_version(3)
                        .zotero_server_id(server_id)
                        .body(body)
                        .send()
                        .await
                }
            })
            .await?;
        Ok(rv.into_inner())
    }
}

/// Read methods are available only for read-capable transports.
impl<TClient> ZoteroService<TClient>
where
    TClient: ReadCapable,
{
    /// Retrieves a single item by key from the local API.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn get_item(&self, item_key: &str) -> Result<VersionedResponse<types::Item>, ReadError> {
        let ik = key::<types::GetItemItemKey>(item_key)?;
        let rv = self
            .call(RequestClass::get(), |r| {
                let ik = ik.clone();
                async move {
                    r.sdk.get_item().library_type(r.lt).library_id(r.id).item_key(ik).zotero_api_version(3).send().await
                }
            })
            .await?;
        Ok(Self::versioned(rv))
    }

    /// Retrieves multiple items by key, collecting partial failures for
    /// keys that could not be resolved.
    ///
    /// This is the batch fetch used by the `zotero_get_items` MCP tool. It
    /// issues one local-API request per key and collects successes and
    /// failures separately so the handler can report partial results.
    ///
    /// Returns the successfully resolved items, the partial failures, and
    /// the most recent `library_version` observed across the batch.
    pub(crate) async fn get_items(
        &self,
        item_keys: &[String],
    ) -> Result<(Vec<types::Item>, Vec<crate::zotero::contracts::PartialFailure>, Option<i64>), ReadError> {
        let mut items = Vec::with_capacity(item_keys.len());
        let mut failures = Vec::new();
        let mut library_version: Option<i64> = None;

        for key in item_keys {
            match self.get_item(key).await {
                Ok(resp) => {
                    items.push(resp.data);
                    if library_version.is_none() {
                        library_version = resp.library_version;
                    }
                }
                Err(e) => {
                    let retryable = !matches!(
                        &e.0,
                        ZoteroApiError::Api {
                            status: 404,
                            ..
                        }
                    );
                    failures.push(crate::zotero::contracts::PartialFailure {
                        target: key.clone(),
                        message: format!("{e}"),
                        retryable,
                    });
                }
            }
        }

        Ok((items, failures, library_version))
    }

    /// Retrieves multiple items by key with optional expansions (notes,
    /// attachments, full-text).
    ///
    /// This is the batch fetch used by the `zotero_get_items` MCP tool. It
    /// fetches the base items, then for each item, if the corresponding
    /// include flag is set, fetches the expansion data.
    ///
    /// Returns the item bundles, partial failures, warnings, and the most
    /// recent `library_version` observed across the batch.
    pub(crate) async fn get_items_with_expansions(
        &self,
        item_keys: &[String],
        include_notes: bool,
        include_attachments: bool,
        fulltext_mode: FulltextMode,
    ) -> Result<(Vec<ItemBundle>, Vec<crate::zotero::contracts::PartialFailure>, Vec<String>, Option<i64>), ReadError>
    {
        let (items, failures, library_version) = self.get_items(item_keys).await?;

        let mut bundles: Vec<ItemBundle> = Vec::with_capacity(items.len());
        let mut warnings = Vec::new();

        for item in items {
            let item_key = item.key.clone();

            let notes = if include_notes {
                match self.get_item_children_filtered(&item_key, Some("note")).await {
                    Ok(resp) => Some(resp.data.into_iter().map(crate::zotero::contracts::Item::from).collect()),
                    Err(e) => {
                        warnings.push(format!("Failed to fetch notes for {item_key}: {e}"));
                        None
                    }
                }
            } else {
                None
            };

            let attachments = if include_attachments {
                match self.get_item_children_filtered(&item_key, Some("attachment")).await {
                    Ok(resp) => Some(resp.data.into_iter().map(crate::zotero::contracts::Item::from).collect()),
                    Err(e) => {
                        warnings.push(format!("Failed to fetch attachments for {item_key}: {e}"));
                        None
                    }
                }
            } else {
                None
            };

            let fulltext = match fulltext_mode {
                FulltextMode::None => None,
                FulltextMode::Excerpt | FulltextMode::Full => match self.get_item_fulltext(&item_key).await {
                    Ok(resp) => {
                        if matches!(fulltext_mode, FulltextMode::Excerpt) {
                            // Truncate to first 500 chars for excerpt mode.
                            let mut ft = resp.data;
                            if ft.content.len() > 500 {
                                ft.content = ft.content.chars().take(500).collect::<String>() + "…";
                            }
                            Some(crate::zotero::contracts::FulltextContent::from(ft))
                        } else {
                            Some(crate::zotero::contracts::FulltextContent::from(resp.data))
                        }
                    }
                    Err(e) => {
                        warnings.push(format!("Failed to fetch fulltext for {item_key}: {e}"));
                        None
                    }
                },
            };

            bundles.push(ItemBundle {
                item: crate::zotero::contracts::Item::from(item),
                notes,
                attachments,
                fulltext,
            });
        }

        Ok((bundles, failures, warnings, library_version))
    }

    /// Resolves an attachment key from a parent item's children, using the
    /// specified selection mode.
    ///
    /// Used by `zotero_get_attachment_content` when `target.kind = parent_item`.
    /// Returns the resolved attachment key, or an error if no matching
    /// attachment is found.
    pub(crate) async fn resolve_attachment_target(
        &self,
        parent_item_key: &str,
        selection_mode: AttachmentSelectionMode,
    ) -> Result<String, ReadError> {
        let children_resp = self.get_item_children_filtered(parent_item_key, Some("attachment")).await?;

        let attachments = children_resp.data;
        if attachments.is_empty() {
            return Err(ReadError::from(ZoteroApiError::Config(format!(
                "No attachments found for parent item {parent_item_key}"
            ))));
        }

        match selection_mode {
            AttachmentSelectionMode::FirstAttachment => {
                attachments.into_iter().next().map(|a| a.key).ok_or_else(|| {
                    ReadError::from(ZoteroApiError::Config(format!(
                        "No attachment found for parent item {parent_item_key}"
                    )))
                })
            }
            AttachmentSelectionMode::FirstPdf => {
                // The generated ItemData type does not expose contentType or
                // filename fields. We check the title for ".pdf" extension as
                // a heuristic. If no PDF is found, return an error.
                let pdf = attachments
                    .into_iter()
                    .find(|a| a.data.title.as_deref().map(|t| t.to_lowercase().ends_with(".pdf")).unwrap_or(false));
                pdf.map(|a| a.key).ok_or_else(|| {
                    ReadError::from(ZoteroApiError::Config(format!(
                        "No PDF attachment found for parent item {parent_item_key}"
                    )))
                })
            }
        }
    }

    /// Retrieves the child items (notes, attachments) of a parent item.
    ///
    /// Uses the active library identity stored in the service.
    ///
    /// Used by `zotero_get_items` with `include` expansions and by
    /// `zotero_get_attachment_content` for parent-item targeting.
    pub async fn get_item_children(&self, item_key: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.get_item_children_filtered(item_key, None).await
    }

    /// Retrieves child items of a parent item, optionally filtered by item type.
    ///
    /// Used by `zotero_get_attachment_content` when `target.kind = parent_item`
    /// to resolve the attachment via the parent's children.
    pub(crate) async fn get_item_children_filtered(
        &self,
        item_key: &str,
        item_type_filter: Option<&str>,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let ik = key::<types::ListItemChildrenItemKey>(item_key)?;
        let rv = self
            .call(RequestClass::get(), |r| {
                let ik = ik.clone();
                async move {
                    let mut builder = r
                        .sdk
                        .list_item_children()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .zotero_api_version(3);
                    if let Some(it) = item_type_filter {
                        builder = builder.item_type(it);
                    }
                    builder.send().await
                }
            })
            .await?;
        Ok(Self::versioned(rv))
    }

    /// Performs a Zotero-native metadata search for items.
    ///
    /// This is the local-API `q` search, distinct from semantic retrieval
    /// (Qdrant) — see `ARCHITECTURE.md` invariant #8.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn search_items(&self, query: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let rv = self
            .call(RequestClass::get(), |r| async move {
                r.sdk.list_items().library_type(r.lt).library_id(r.id).q(query).zotero_api_version(3).send().await
            })
            .await?;
        Self::versioned_items(rv)
    }

    /// Performs an advanced Zotero-native search with filters, sort, and
    /// cursor-based pagination.
    ///
    /// This is the full search used by the `zotero_search_items` MCP tool.
    /// It supports query text, search mode, collection/tag/item-type filters,
    /// sort, and offset-based pagination exposed as opaque cursors.
    ///
    /// If `collection_keys` is non-empty, the search routes through
    /// `/collections/<key>/items` using the first key to apply the collection
    /// filter server-side. Multiple collection keys are not supported in v1 —
    /// the handler adds a warning if more than one key is provided.
    pub(crate) async fn search_items_advanced(
        &self,
        params: &SearchParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let (page_limit, start) = page(params.limit, params.cursor)?;

        // Build the tag query string from tags_all and tags_any.
        let tag_query = build_tag_query(params.tags_all, params.tags_any);
        let item_type_query = build_item_type_query(params.item_types);
        let SearchParams {
            query,
            qmode,
            sort_field,
            sort_direction,
            include_trashed,
            ..
        } = *params;

        // Route through collection-scoped endpoint if at least one collection key is given.
        if let Some(ck) = params.collection_keys.first() {
            let ck = key::<types::ListCollectionItemsCollectionKey>(ck)?;
            let rv = self
                .call(RequestClass::get(), |r| {
                    let ck = ck.clone();
                    let (item_type_query, tag_query) = (&item_type_query, &tag_query);
                    async move {
                        let mut builder = r
                            .sdk
                            .list_collection_items()
                            .library_type(r.lt)
                            .library_id(r.id)
                            .collection_key(ck)
                            .q(query)
                            .limit(page_limit)
                            .start(start)
                            .zotero_api_version(3);

                        if let Some(qmode) = qmode {
                            builder = builder.qmode(qmode);
                        }
                        if !item_type_query.is_empty() {
                            builder = builder.item_type(item_type_query);
                        }
                        if !tag_query.is_empty() {
                            builder = builder.tag(tag_query);
                        }
                        // include_trashed is not supported on the collection-scoped endpoint.
                        if let Some(field) = sort_field {
                            builder = builder.sort(field);
                        }
                        if let Some(dir) = sort_direction {
                            builder = builder.direction(dir);
                        }

                        builder.send().await
                    }
                })
                .await?;
            return Ok(Self::versioned(rv));
        }

        // Default: use the /items endpoint (no collection filter).
        let rv = self
            .call(RequestClass::get(), |r| {
                let (item_type_query, tag_query) = (&item_type_query, &tag_query);
                async move {
                    let mut builder = r
                        .sdk
                        .list_items()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .q(query)
                        .limit(page_limit)
                        .start(start)
                        .zotero_api_version(3);

                    if let Some(qmode) = qmode {
                        builder = builder.qmode(qmode);
                    }
                    if !item_type_query.is_empty() {
                        builder = builder.item_type(item_type_query);
                    }
                    if !tag_query.is_empty() {
                        builder = builder.tag(tag_query);
                    }
                    if include_trashed {
                        builder = builder.include_trashed(1i64);
                    }
                    if let Some(field) = sort_field {
                        builder = builder.sort(field);
                    }
                    if let Some(dir) = sort_direction {
                        builder = builder.direction(dir);
                    }

                    builder.send().await
                }
            })
            .await?;
        Self::versioned_items(rv)
    }

    /// Lists all collections in the library.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn list_collections(&self) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let rv = self
            .call(RequestClass::get(), |r| async move {
                r.sdk.list_collections().library_type(r.lt).library_id(r.id).zotero_api_version(3).send().await
            })
            .await?;
        Self::versioned_collections(rv)
    }

    /// Lists collections with pagination support.
    ///
    /// Used by the `zotero_list_collections` MCP tool. Supports cursor-based
    /// pagination via the `Total-Results` header.
    ///
    /// `root_collection_key` is not a direct query parameter on `/collections` (the Zotero API
    /// uses `/collections/<key>/collections` for sub-collections), so v1 lists all collections and
    /// lets the caller filter client-side; the MCP handler adds a warning if it is set.
    pub(crate) async fn list_collections_paged(
        &self,
        params: &CollectionListParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let (page_limit, start) = page(params.limit, params.cursor)?;
        let rv = self
            .call(RequestClass::get(), |r| async move {
                r.sdk
                    .list_collections()
                    .library_type(r.lt)
                    .library_id(r.id)
                    .limit(page_limit)
                    .start(start)
                    .zotero_api_version(3)
                    .send()
                    .await
            })
            .await?;
        Self::versioned_collections(rv)
    }

    /// Lists the items in a collection.
    ///
    /// Uses the active library identity stored in the service.
    ///
    /// Used by `zotero_list_collections` with scope expansion (group 2).
    pub async fn get_collection_items(
        &self,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let ck = key::<types::ListCollectionItemsCollectionKey>(collection_key)?;
        let rv = self
            .call(RequestClass::get(), |r| {
                let ck = ck.clone();
                async move {
                    r.sdk
                        .list_collection_items()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .collection_key(ck)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await?;
        Ok(Self::versioned(rv))
    }

    /// Lists all tags in the library.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn list_tags(&self) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let rv = self
            .call(RequestClass::get(), |r| async move {
                r.sdk.list_tags().library_type(r.lt).library_id(r.id).zotero_api_version(3).send().await
            })
            .await?;
        Ok(Self::versioned(rv))
    }

    /// Lists tags with filters and pagination support.
    ///
    /// Used by the `zotero_list_tags` MCP tool. Supports prefix filtering
    /// (via the `q` parameter), collection-scoped tags (via the
    /// `/collections/<key>/tags` endpoint), and cursor-based pagination.
    pub(crate) async fn list_tags_paged(
        &self,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let (page_limit, start) = page(params.limit, params.cursor)?;

        // Route through collection-scoped endpoint if a collection key is given.
        // Note: ListCollectionTags does not support q/prefix filtering; prefix
        // filtering is applied client-side by the caller if needed.
        if let Some(ck) = params.collection_key {
            let ck = key::<types::ListCollectionTagsCollectionKey>(ck)?;
            let rv = self
                .call(RequestClass::get(), |r| {
                    let ck = ck.clone();
                    async move {
                        r.sdk
                            .list_collection_tags()
                            .library_type(r.lt)
                            .library_id(r.id)
                            .collection_key(ck)
                            .limit(page_limit)
                            .start(start)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await?;
            return Ok(Self::versioned(rv));
        }

        // Default: use the /tags endpoint.
        let prefix = params.prefix;
        let rv = self
            .call(RequestClass::get(), |r| async move {
                let mut builder = r
                    .sdk
                    .list_tags()
                    .library_type(r.lt)
                    .library_id(r.id)
                    .limit(page_limit)
                    .start(start)
                    .zotero_api_version(3);
                if let Some(prefix) = prefix {
                    builder = builder.q(prefix);
                }
                builder.send().await
            })
            .await?;
        Ok(Self::versioned(rv))
    }

    /// Retrieves full-text content for an attachment item.
    ///
    /// Calls the `/items/<key>/fulltext` endpoint. The generated builder
    /// requires an API key header — the local API ignores it, so we pass
    /// an empty string when no key is configured.
    pub(crate) async fn get_item_fulltext(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<types::FulltextContent>, ReadError> {
        let ik = key::<types::GetItemFulltextItemKey>(item_key)?;
        let rv = self
            .call(RequestClass::get(), |r| {
                let ik = ik.clone();
                async move {
                    r.sdk
                        .get_item_fulltext()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await?;
        Ok(Self::versioned(rv))
    }
}

/// Extracts `Last-Modified-Version` from a write response; a write that omits it is an API error.
fn last_modified_version<T>(rv: &ResponseValue<T>) -> Result<i64, WriteError> {
    extract_version(rv.headers()).ok_or_else(|| WriteError::Api {
        status: 200,
        message: "Missing Last-Modified-Version header in success response".into(),
    })
}

/// Result of a PATCH/DELETE (204 No Content): the target key and the new version header.
fn written<T>(rv: &ResponseValue<T>, item_key: &str) -> Result<WriteResult, WriteError> {
    Ok(WriteResult {
        item_key: item_key.to_owned(),
        new_version: last_modified_version(rv)?,
    })
}

/// Result of a single-object create (POST): unlike PATCH/DELETE it returns 200 with a
/// [`types::MultiWriteResponse`] whose `success` map carries the created key at index `"0"`
/// (exactly one object is always sent).
fn created(rv: ResponseValue<types::MultiWriteResponse>) -> Result<WriteResult, WriteError> {
    let new_version = last_modified_version(&rv)?;
    Ok(WriteResult {
        item_key: extract_created_key(&rv.into_inner())?,
        new_version,
    })
}

/// Runs one operation per element sequentially, collecting per-operation outcomes. With `atomic`,
/// the batch stops after the first error (the Zotero web API has no multi-object transactions).
async fn run_batch<'a, Op, Fut>(operations: &'a [Op], atomic: bool, run: impl Fn(&'a Op) -> Fut) -> Vec<WriteOutcome>
where
    Fut: Future<Output = WriteOutcome>,
{
    let mut results = Vec::with_capacity(operations.len());
    for op in operations {
        let outcome = run(op).await;
        let failed = outcome.status == WriteOutcomeStatus::Error;
        results.push(outcome);
        if atomic && failed {
            break;
        }
    }
    results
}

/// Turns one operation into a [`WriteOutcome`]. `run` is only invoked when not a dry run, so a dry
/// run never awaits. `target` is the dry-run target key and `error_key` the key reported on a
/// failure (a placeholder such as `"new-item"` for creates).
async fn outcome<Fut>(
    op: &str,
    dry_run: bool,
    target: Option<&str>,
    error_key: &str,
    run: impl FnOnce() -> Fut,
) -> WriteOutcome
where
    Fut: Future<Output = Result<WriteResult, WriteError>>,
{
    if dry_run {
        return WriteOutcome::dry_run(op, target.map(str::to_owned));
    }
    match run().await {
        Ok(r) => WriteOutcome::success(op, Some(r.item_key), Some(r.new_version)),
        Err(e) => WriteOutcome::conflict(op, error_key, &e),
    }
}

/// Write methods are available only for write-capable transports.
impl<TClient> ZoteroService<TClient>
where
    TClient: WriteCapable,
{
    /// Partially updates an item via PATCH.
    ///
    /// Only the fields in `patch` are modified; unspecified fields are left
    /// untouched (PATCH semantics — the primary write path per the design
    /// decision in the OpenSpec change).
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
    /// If the item changed since that version, the Zotero API returns 412 and
    /// this method returns [`WriteError::Conflict`].
    ///
    /// Uses the active library identity stored in the service.
    pub async fn patch_item(
        &self,
        item_key: &str,
        version: i64,
        patch: types::ItemPatch,
    ) -> Result<WriteResult, WriteError> {
        let ik = key::<types::PatchItemItemKey>(item_key)?;
        let rv = self
            .write_call(RequestClass::patch(true), item_key, version, |r| {
                let (ik, patch) = (ik.clone(), patch.clone());
                async move {
                    r.sdk
                        .patch_item()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await?;
        written(&rv, item_key)
    }

    /// Creates a new item via POST.
    ///
    /// The `library_version` parameter (if supplied) is forwarded as
    /// `If-Unmodified-Since-Version` for library-level optimistic concurrency.
    /// When no library version is supplied, a `Zotero-Write-Token` is
    /// generated to prevent duplicate writes from retries.
    ///
    /// Returns the created item's key and version. Note: the Zotero API
    /// returns `Success` (200) with a body for creates, not 204.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn create_item(
        &self,
        item: types::ItemData,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let mut results = self.create_items(vec![item], library_version).await?;
        results.pop().unwrap_or_else(|| {
            Err(WriteError::Api {
                status: 200,
                message: "Missing item key in create response success field".into(),
            })
        })
    }

    /// Creates up to [`MAX_WRITE_OBJECTS`] items in one POST (the same request
    /// as [`Self::create_item`]).
    ///
    /// The outer error is a failed request; otherwise there is one result per
    /// item, in input order, whose `new_version` is the library version after
    /// the write.
    pub async fn create_items(
        &self,
        items: Vec<types::ItemData>,
        library_version: Option<i64>,
    ) -> Result<Vec<Result<WriteResult, WriteError>>, WriteError> {
        if items.is_empty() || items.len() > MAX_WRITE_OBJECTS {
            return Err(WriteError::Config(format!(
                "a create request carries 1 to {MAX_WRITE_OBJECTS} items, not {}",
                items.len()
            )));
        }
        let count = items.len();
        let write_token = library_version.is_none().then(generate_write_token);
        // For creates, the "expected version" is the library version if supplied.
        let rv = self
            .create_call("new-item", library_version, write_token.is_some(), |r| {
                let (items, write_token) = (items.clone(), write_token.clone());
                async move {
                    let mut builder = r
                        .sdk
                        .create_items()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(items);
                    if let Some(v) = library_version {
                        builder = builder.if_unmodified_since_version(v);
                    }
                    if let Some(token) = write_token.as_deref() {
                        builder = builder.zotero_write_token(token);
                    }
                    builder.send().await
                }
            })
            .await?;
        let new_version = last_modified_version(&rv)?;
        let response = rv.into_inner();
        Ok((0..count)
            .map(|index| {
                created_key_at(&response, index).map(|item_key| WriteResult {
                    item_key,
                    new_version,
                })
            })
            .collect())
    }

    /// Deletes an item via DELETE.
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
    /// If the item changed since that version, the Zotero API returns 412 and
    /// this method returns [`WriteError::Conflict`].
    ///
    /// Uses the active library identity stored in the service.
    pub async fn delete_item(&self, item_key: &str, version: i64) -> Result<WriteResult, WriteError> {
        let ik = key::<types::DeleteItemItemKey>(item_key)?;
        let rv = self
            .write_call(RequestClass::delete(true), item_key, version, |r| {
                let ik = ik.clone();
                async move {
                    r.sdk
                        .delete_item()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await?;
        written(&rv, item_key)
    }

    // =====================================================================
    // Batch operation methods (called by MCP handlers)
    // =====================================================================

    /// Executes a batch of item operations, returning per-operation outcomes.
    ///
    /// This is the service-level batch orchestrator called by the
    /// `zotero_write_items` MCP handler. Each operation is executed
    /// sequentially; failures are collected as per-operation outcomes rather
    /// than aborting the batch (unless `atomic` is set).
    ///
    /// When `dry_run` is true, operations are validated but not executed.
    pub(crate) async fn execute_item_operations(
        &self,
        operations: &[ItemOperation],
        options: &WriteOptions,
    ) -> Vec<WriteOutcome> {
        run_batch(operations, options.atomic, |op| self.execute_item_operation(op, options)).await
    }

    /// Executes a single item operation.
    async fn execute_item_operation(&self, op: &ItemOperation, options: &WriteOptions) -> WriteOutcome {
        let dry = options.dry_run;
        let lv = options.expected_library_version;
        match op {
            ItemOperation::CreateItem {
                item,
            } => outcome("create_item", dry, None, "new-item", || self.create_item_from_json(item.clone(), lv)).await,
            ItemOperation::PatchItem {
                item_key,
                expected_version,
                changes,
            } => {
                outcome("patch_item", dry, Some(item_key), item_key, || {
                    self.patch_item_from_json(item_key, *expected_version, &changes.fields)
                })
                .await
            }
            ItemOperation::TrashItem {
                item_key,
                expected_version,
            } => {
                outcome("trash_item", dry, Some(item_key), item_key, || self.trash_item(item_key, *expected_version))
                    .await
            }
            ItemOperation::CreateNote {
                parent_item_key,
                note_html,
            } => {
                outcome("create_note", dry, Some(parent_item_key), parent_item_key, || {
                    self.create_note(parent_item_key, note_html, lv)
                })
                .await
            }
            ItemOperation::PatchNote {
                note_key,
                expected_version,
                note_html,
            } => {
                outcome("patch_note", dry, Some(note_key), note_key, || {
                    self.patch_note(note_key, *expected_version, note_html)
                })
                .await
            }
            ItemOperation::UpdateTags {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                outcome("update_tags", dry, Some(item_key), item_key, || {
                    self.update_tags(item_key, *expected_version, add.as_deref(), remove.as_deref(), set.as_deref())
                })
                .await
            }
            ItemOperation::UpdateRelations {
                item_key,
                expected_version,
                add,
                remove,
            } => {
                outcome("update_relations", dry, Some(item_key), item_key, || {
                    self.update_relations(item_key, *expected_version, add.as_deref(), remove.as_deref())
                })
                .await
            }
            ItemOperation::UpdateCollections {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                outcome("update_collections", dry, Some(item_key), item_key, || {
                    self.update_collections(
                        item_key,
                        *expected_version,
                        add.as_deref(),
                        remove.as_deref(),
                        set.as_deref(),
                    )
                })
                .await
            }
        }
    }

    /// Executes a batch of collection operations, returning per-operation outcomes.
    pub(crate) async fn execute_collection_operations(
        &self,
        operations: &[CollectionOperation],
        options: &WriteOptions,
    ) -> Vec<WriteOutcome> {
        run_batch(operations, options.atomic, |op| self.execute_collection_operation(op, options)).await
    }

    /// Executes a single collection operation.
    async fn execute_collection_operation(&self, op: &CollectionOperation, options: &WriteOptions) -> WriteOutcome {
        let dry = options.dry_run;
        match op {
            CollectionOperation::CreateCollection {
                name,
                parent_collection_key,
            } => {
                outcome("create_collection", dry, None, "new-collection", || {
                    self.create_collection(name, parent_collection_key.as_deref(), options.expected_library_version)
                })
                .await
            }
            CollectionOperation::RenameCollection {
                collection_key,
                expected_version,
                name,
            } => {
                outcome("rename_collection", dry, Some(collection_key), collection_key, || {
                    self.rename_collection(collection_key, *expected_version, name)
                })
                .await
            }
            CollectionOperation::ReparentCollection {
                collection_key,
                expected_version,
                parent_collection_key,
            } => {
                outcome("reparent_collection", dry, Some(collection_key), collection_key, || {
                    self.reparent_collection(collection_key, *expected_version, parent_collection_key.as_deref())
                })
                .await
            }
            CollectionOperation::TrashCollection {
                collection_key,
                expected_version,
            } => {
                outcome("trash_collection", dry, Some(collection_key), collection_key, || {
                    self.trash_collection(collection_key, *expected_version)
                })
                .await
            }
        }
    }

    /// Executes a batch of attachment operations, returning per-operation outcomes.
    pub(crate) async fn execute_attachment_operations(
        &self,
        operations: &[AttachmentOperation],
        options: &WriteOptions,
    ) -> Vec<WriteOutcome> {
        run_batch(operations, options.atomic, |op| self.execute_attachment_operation(op, options)).await
    }

    /// Executes a single attachment operation.
    async fn execute_attachment_operation(&self, op: &AttachmentOperation, options: &WriteOptions) -> WriteOutcome {
        let dry = options.dry_run;
        match op {
            AttachmentOperation::AttachFile {
                parent_item_key,
                file_path,
                title,
            } => {
                outcome("attach_file", dry, Some(parent_item_key), parent_item_key, || {
                    self.attach_file(parent_item_key, file_path, title.as_deref(), options.expected_library_version)
                })
                .await
            }
            AttachmentOperation::ReplaceFile {
                attachment_key,
                expected_version,
                file_path,
            } => {
                outcome("replace_file", dry, Some(attachment_key), attachment_key, || {
                    self.replace_file(attachment_key, *expected_version, file_path)
                })
                .await
            }
            AttachmentOperation::TrashAttachment {
                attachment_key,
                expected_version,
            } => {
                outcome("trash_attachment", dry, Some(attachment_key), attachment_key, || {
                    self.trash_item(attachment_key, *expected_version)
                })
                .await
            }
        }
    }

    // =====================================================================
    // Individual write methods (item operations)
    // =====================================================================

    /// Creates an item from JSON by converting to typed `ItemData`.
    async fn create_item_from_json(
        &self,
        item: serde_json::Value,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let typed = serde_json::from_value::<types::ItemData>(item)
            .map_err(|e| WriteError::Config(format!("invalid item payload: {e}")))?;
        self.create_item(typed, library_version).await
    }

    /// Patches an item from a JSON merge patch by converting to typed `ItemPatch`.
    async fn patch_item_from_json(
        &self,
        item_key: &str,
        expected_version: i64,
        patch: &serde_json::Value,
    ) -> Result<WriteResult, WriteError> {
        let typed = serde_json::from_value::<types::ItemPatch>(patch.clone())
            .map_err(|e| WriteError::Config(format!("invalid item patch payload: {e}")))?;
        self.patch_item(item_key, expected_version, typed).await
    }

    /// Moves an item (or attachment) to Zotero's trash: a versioned PATCH setting `deleted` to 1,
    /// which the user can undo in Zotero, unlike [`Self::delete_item`].
    pub async fn trash_item(&self, item_key: &str, expected_version: i64) -> Result<WriteResult, WriteError> {
        let patch = types::ItemPatch {
            deleted: Some(1),
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    /// Creates a note item as a child of the specified parent.
    ///
    /// The Zotero API stores note content in the `note` field.
    pub async fn create_note(
        &self,
        parent_item_key: &str,
        note_html: &str,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let note_item = types::ItemData {
            item_type: "note".to_owned(),
            note: Some(note_html.to_owned()),
            parent_item: Some(parent_item_key.to_owned()),
            ..Default::default()
        };
        self.create_item(note_item, library_version).await
    }

    /// Patches a note's HTML content.
    pub async fn patch_note(
        &self,
        note_key: &str,
        expected_version: i64,
        note_html: &str,
    ) -> Result<WriteResult, WriteError> {
        let patch = types::ItemPatch {
            note: Some(note_html.to_owned()),
            ..Default::default()
        };
        self.patch_item(note_key, expected_version, patch).await
    }

    /// Updates tags on an item.
    ///
    /// - If `set` is provided, replaces all tags with the specified set.
    /// - If `add` and/or `remove` are provided, fetches the current tags and
    ///   computes the new set (Zotero's PATCH replaces the entire tags array).
    pub async fn update_tags(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[String]>,
        remove: Option<&[String]>,
        set: Option<&[String]>,
    ) -> Result<WriteResult, WriteError> {
        let new_tags: Vec<types::Tag> = if let Some(set_tags) = set {
            set_tags
                .iter()
                .map(|t| types::Tag {
                    tag: t.clone(),
                    type_: None,
                })
                .collect()
        } else {
            // Need to fetch current tags for incremental update.
            let current = self.get_item_to_write(item_key).await?;
            let mut current_tags: Vec<String> = current.data.tags.iter().map(|t| t.tag.clone()).collect();
            if let Some(remove_tags) = remove {
                current_tags.retain(|t| !remove_tags.contains(t));
            }
            if let Some(add_tags) = add {
                for t in add_tags {
                    if !current_tags.contains(t) {
                        current_tags.push(t.clone());
                    }
                }
            }
            current_tags
                .into_iter()
                .map(|t| types::Tag {
                    tag: t,
                    type_: None,
                })
                .collect()
        };

        let patch = types::ItemPatch {
            tags: new_tags,
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    /// Updates relations on an item.
    ///
    /// Fetches the current relations and applies the specified additions and
    /// removals. Relations are stored as a predicate→target map in the Zotero API.
    pub(crate) async fn update_relations(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[crate::zotero::contracts::Relation]>,
        remove: Option<&[crate::zotero::contracts::Relation]>,
    ) -> Result<WriteResult, WriteError> {
        let current = self.get_item_to_write(item_key).await?;
        let mut relations = std::collections::HashMap::<String, String>::new();
        if let Some(current_relations) = current.data.relations {
            for (predicate, value) in current_relations.0 {
                let target = match value {
                    types::ReadRelationValue::String(target) => Some(target),
                    types::ReadRelationValue::Array(targets) if targets.is_empty() => None,
                    types::ReadRelationValue::Array(targets) if targets.len() == 1 => targets.into_iter().next(),
                    types::ReadRelationValue::Array(targets) => {
                        return Err(WriteError::Config(format!(
                            "cannot update relations: predicate {predicate:?} has {} current targets; multi-target current relation shape is unsupported",
                            targets.len()
                        )));
                    }
                };
                if let Some(target) = target {
                    relations.insert(predicate, target);
                }
            }
        }

        if let Some(remove_rels) = remove {
            for rel in remove_rels {
                // Relations map predicate→target. Remove matching entries.
                relations.retain(|pred, target| !(*pred == rel.predicate && *target == rel.target));
            }
        }
        if let Some(add_rels) = add {
            for rel in add_rels {
                relations.insert(rel.predicate.clone(), rel.target.clone());
            }
        }

        let patch = types::ItemPatch {
            relations: Some(types::Relations::from(relations)),
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    /// Updates collection membership for an item.
    ///
    /// - If `set` is provided, replaces all collection memberships.
    /// - If `add` and/or `remove` are provided, fetches the current collections
    ///   and computes the new set.
    pub async fn update_collections(
        &self,
        item_key: &str,
        expected_version: i64,
        add: Option<&[String]>,
        remove: Option<&[String]>,
        set: Option<&[String]>,
    ) -> Result<WriteResult, WriteError> {
        let new_collections: Vec<String> = if let Some(set_cols) = set {
            set_cols.to_vec()
        } else {
            let current = self.get_item_to_write(item_key).await?;
            let mut cols = current.data.collections;
            if let Some(remove_cols) = remove {
                cols.retain(|c| !remove_cols.contains(c));
            }
            if let Some(add_cols) = add {
                for c in add_cols {
                    if !cols.contains(c) {
                        cols.push(c.clone());
                    }
                }
            }
            cols
        };

        let patch = types::ItemPatch {
            collections: new_collections,
            ..Default::default()
        };
        self.patch_item(item_key, expected_version, patch).await
    }

    // =====================================================================
    // Collection write methods
    // =====================================================================

    /// Creates a new collection via POST.
    ///
    /// The `library_version` parameter (if supplied) is forwarded as
    /// `If-Unmodified-Since-Version` for library-level optimistic concurrency.
    pub async fn create_collection(
        &self,
        name: &str,
        parent_collection_key: Option<&str>,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let collection = types::CollectionData {
            name: name.to_owned(),
            parent_collection: parent_collection_key
                .map(|s| types::CollectionDataParentCollection::String(s.to_owned())),
            ..Default::default()
        };
        let write_token = library_version.is_none().then(generate_write_token);
        let rv = self
            .create_call("new-collection", library_version, write_token.is_some(), |r| {
                let (collection, write_token) = (collection.clone(), write_token.clone());
                async move {
                    let mut builder = r
                        .sdk
                        .create_collections()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(vec![collection]);
                    if let Some(v) = library_version {
                        builder = builder.if_unmodified_since_version(v);
                    }
                    if let Some(token) = write_token.as_deref() {
                        builder = builder.zotero_write_token(token);
                    }
                    builder.send().await
                }
            })
            .await?;
        created(rv)
    }

    /// Renames a collection via PATCH.
    pub async fn rename_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        name: &str,
    ) -> Result<WriteResult, WriteError> {
        let patch = types::CollectionPatch {
            name: Some(name.to_owned()),
            parent_collection: None,
            relations: None,
        };
        self.patch_collection(collection_key, expected_version, patch).await
    }

    /// Reparents a collection via PATCH.
    pub async fn reparent_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        parent_collection_key: Option<&str>,
    ) -> Result<WriteResult, WriteError> {
        let parent = parent_collection_key
            .map(|s| types::CollectionPatchParentCollection::String(s.to_owned()))
            .or(Some(types::CollectionPatchParentCollection::Boolean(false)));
        let patch = types::CollectionPatch {
            name: None,
            parent_collection: parent,
            relations: None,
        };
        self.patch_collection(collection_key, expected_version, patch).await
    }

    /// Trashes (deletes) a collection via DELETE.
    pub async fn trash_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        let ck = key::<types::DeleteCollectionCollectionKey>(collection_key)?;
        let rv = self
            .write_call(RequestClass::delete(true), collection_key, expected_version, |r| {
                let ck = ck.clone();
                async move {
                    r.sdk
                        .delete_collection()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await?;
        written(&rv, collection_key)
    }

    /// Patches a collection via PATCH (shared helper).
    async fn patch_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        patch: types::CollectionPatch,
    ) -> Result<WriteResult, WriteError> {
        let ck = key::<types::PatchCollectionCollectionKey>(collection_key)?;
        let rv = self
            .write_call(RequestClass::patch(true), collection_key, expected_version, |r| {
                let (ck, patch) = (ck.clone(), patch.clone());
                async move {
                    r.sdk
                        .patch_collection()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await?;
        written(&rv, collection_key)
    }

    // =====================================================================
    // Attachment write methods
    // =====================================================================

    /// Attaches a file to an item via the full Zotero upload workflow.
    ///
    /// Steps:
    /// 1. Create attachment item (POST /items with itemType=attachment)
    /// 2. Get upload authorization (POST /items/{key}/file with If-None-Match: *)
    /// 3. Upload file to the returned URL (prefix + file + suffix)
    /// 4. Register upload (POST /items/{key}/file with upload=uploadKey)
    pub async fn attach_file(
        &self,
        parent_item_key: &str,
        file_path: &str,
        title: Option<&str>,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        // Read file contents (blocking I/O — delegated to spawn_blocking).
        let file_data = read_file_blocking(file_path).await?;
        let filename = filename_from_path(file_path)?;

        let content_type = mime_type_from_extension(filename);

        // Step 1: Create attachment item.
        let attachment_title = title.unwrap_or(filename);
        let attachment_item = types::ItemData {
            item_type: "attachment".to_owned(),
            content_type: Some(content_type.to_owned()),
            filename: Some(filename.to_owned()),
            link_mode: Some("imported_file".to_owned()),
            parent_item: Some(parent_item_key.to_owned()),
            title: Some(attachment_title.to_owned()),
            ..Default::default()
        };
        let create_result = self.create_attachment(attachment_item, library_version).await?;
        self.upload_new_file(&create_result.item_key, filename, &file_data).await?;
        Ok(create_result)
    }

    /// Creates an attachment item. Zotero applies the fields of a created item in the order of its
    /// JSON, and `filename` needs `linkMode` set first (the local API refuses the item otherwise:
    /// "Link mode must be set before setting attachment path"). Serialised items order their
    /// fields alphabetically, so the filename follows in a patch of the new attachment; when that
    /// patch fails the attachment is deleted again.
    pub(crate) async fn create_attachment(
        &self,
        mut attachment: types::ItemData,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let filename = attachment.filename.take();
        let created = self.create_item(attachment, library_version).await?;
        let Some(filename) = filename else {
            return Ok(created);
        };
        let patch = types::ItemPatch {
            filename: Some(filename),
            ..Default::default()
        };
        match self.patch_item(&created.item_key, created.new_version, patch).await {
            Ok(patched) => Ok(patched),
            Err(error) => {
                if let Err(cleanup) = self.delete_item(&created.item_key, created.new_version).await {
                    tracing::warn!(attachment = %created.item_key, error = %cleanup, "a nameless attachment could not be deleted");
                }
                Err(error)
            }
        }
    }

    /// Uploads the file of a new (fileless) stored attachment: upload authorization with
    /// `If-None-Match: *`, the upload itself unless the server already has the file, and its
    /// registration (steps 2-4 of [`Self::attach_file`]). The local API answers with an upload URL
    /// on itself, the web API with one on its storage service.
    pub(crate) async fn upload_new_file(
        &self,
        attachment_key: &str,
        filename: &str,
        file_data: &[u8],
    ) -> Result<(), WriteError> {
        let md5_hash = compute_md5_hex(file_data);
        let filesize = file_data.len() as i64;
        let mtime = current_mtime_millis();

        // Step 2: Get upload authorization.
        let auth_response = self.authorize_upload(attachment_key, filename, &md5_hash, filesize, mtime, None).await?;

        // If the file already exists (exists=1), skip upload.
        if auth_response.exists.map(|e| *e == 1).unwrap_or(false) {
            return Ok(());
        }

        // Step 3: Upload file to the returned URL.
        if let (Some(upload_url), Some(prefix), Some(suffix)) =
            (auth_response.url.as_deref(), auth_response.prefix.as_deref(), auth_response.suffix.as_deref())
        {
            self.upload_file(upload_url, &auth_response.content_type, prefix, file_data, suffix).await?;
        } else {
            return Err(WriteError::Api {
                status: 200,
                message: "Upload authorization response missing url/prefix/suffix".into(),
            });
        }

        // Step 4: Register upload.
        let upload_key = auth_response.upload_key.ok_or_else(|| WriteError::Api {
            status: 200,
            message: "Upload authorization response missing uploadKey".into(),
        })?;
        self.register_upload(attachment_key, &upload_key).await?;
        Ok(())
    }

    /// Replaces the file content of an existing attachment.
    ///
    /// Uses `If-Match: <existing_md5>` (the attachment's current file MD5) for
    /// the upload authorization, as required by the Zotero file replace flow.
    /// The `expected_version` parameter is used as an item-level precondition
    /// (`If-Unmodified-Since-Version`) when fetching the attachment item.
    pub async fn replace_file(
        &self,
        attachment_key: &str,
        expected_version: i64,
        file_path: &str,
    ) -> Result<WriteResult, WriteError> {
        // Read file contents (blocking I/O — delegated to spawn_blocking).
        let file_data = read_file_blocking(file_path).await?;
        let filename = filename_from_path(file_path)?;

        let md5_hash = compute_md5_hex(&file_data);
        let filesize = file_data.len() as i64;
        let mtime = current_mtime_millis();

        // Fetch the attachment item via raw HTTP to get its current `md5` field.
        // The generated `ItemData` type doesn't capture `md5`, so we parse the
        // raw JSON response. We also check the item version precondition here.
        let existing_md5 = self.get_attachment_md5(attachment_key, expected_version).await?;

        // Get upload authorization with If-Match (for replace) or If-None-Match
        // (for new files without an existing MD5).
        let auth_response = self
            .authorize_upload(attachment_key, filename, &md5_hash, filesize, mtime, existing_md5.as_deref())
            .await?;

        if auth_response.exists.map(|e| *e == 1).unwrap_or(false) {
            // File already exists on server — return the current item version.
            return Ok(WriteResult {
                item_key: attachment_key.to_owned(),
                new_version: expected_version,
            });
        }

        // Upload file.
        if let (Some(upload_url), Some(prefix), Some(suffix)) =
            (auth_response.url.as_deref(), auth_response.prefix.as_deref(), auth_response.suffix.as_deref())
        {
            self.upload_file(upload_url, &auth_response.content_type, prefix, &file_data, suffix).await?;
        } else {
            return Err(WriteError::Api {
                status: 200,
                message: "Upload authorization response missing url/prefix/suffix".into(),
            });
        }

        // Register upload and capture the actual post-write version.
        let upload_key = auth_response.upload_key.ok_or_else(|| WriteError::Api {
            status: 200,
            message: "Upload authorization response missing uploadKey".into(),
        })?;
        let new_version = self.register_upload(attachment_key, &upload_key).await?;

        // Fall back to the expected version if the server didn't return a
        // Last-Modified-Version header (shouldn't happen, but be defensive).
        Ok(WriteResult {
            item_key: attachment_key.to_owned(),
            new_version: new_version.unwrap_or(expected_version),
        })
    }

    /// Fetches the `md5` field of an attachment item via typed GET.
    ///
    /// The `expected_version` is used only for conflict reporting metadata.
    async fn get_attachment_md5(&self, item_key: &str, expected_version: i64) -> Result<Option<String>, WriteError> {
        let rv = self.get_item_to_write_with(item_key, expected_version).await?;
        Ok(rv.data.md5.filter(|s| !s.is_empty()))
    }

    // =====================================================================
    // Internal helpers (file upload protocol)
    // =====================================================================

    /// Fetches an item through this write service's own API (for incremental updates in write
    /// flows).
    ///
    /// This is used by `update_tags`, `update_relations`, and `update_collections`
    /// to fetch the current item state before computing incremental changes. It reads through the
    /// API that writes (not the read routing) because versions are per API.
    async fn get_item_to_write(&self, item_key: &str) -> Result<types::Item, WriteError> {
        self.get_item_to_write_with(item_key, 0).await
    }

    /// [`Self::get_item_to_write`] reporting `expected_version` if the read conflicts.
    async fn get_item_to_write_with(&self, item_key: &str, expected_version: i64) -> Result<types::Item, WriteError> {
        let ik = key::<types::GetItemItemKey>(item_key)?;
        let rv = self
            .write_call(RequestClass::get(), item_key, expected_version, |r| {
                let ik = ik.clone();
                async move {
                    r.sdk
                        .get_item()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await?;
        Ok(rv.into_inner())
    }

    /// Gets upload authorization for a file attachment.
    ///
    /// Sends a POST to `/{libraryType}/{libraryId}/items/{itemKey}/file` with
    /// the file's MD5, size, and mtime. Uses `If-None-Match: *` for new uploads
    /// or `If-Match: <md5>` for replacements.
    async fn authorize_upload(
        &self,
        item_key: &str,
        filename: &str,
        md5: &str,
        filesize: i64,
        mtime: i64,
        existing_md5: Option<&str>,
    ) -> Result<types::FileUploadAuthResponse, WriteError> {
        let ik = key::<types::AuthorizeFileUploadItemKey>(item_key)?;
        let auth_request = types::FileUploadAuthRequest {
            filename: Some(filename.to_owned()),
            filesize: Some(filesize),
            md5: Some(md5.to_owned()),
            mtime: Some(mtime),
            ..Default::default()
        };
        let rv = self
            .write_call(RequestClass::post(), item_key, 0, |r| {
                let ik = ik.clone();
                let auth_request = auth_request.clone();
                async move {
                    let builder = r
                        .sdk
                        .authorize_file_upload()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(auth_request);
                    match existing_md5 {
                        Some(existing) => builder.if_match(existing),
                        None => builder.if_none_match("*"),
                    }
                    .send()
                    .await
                }
            })
            .await?;
        Ok(rv.into_inner())
    }

    /// Uploads file content to the external upload URL.
    ///
    /// The body is `prefix + file_contents + suffix` as raw bytes, with the
    /// content type from the authorization response.
    async fn upload_file(
        &self,
        url: &str,
        content_type: &Option<String>,
        prefix: &str,
        file_data: &[u8],
        suffix: &str,
    ) -> Result<(), WriteError> {
        let prefix_bytes = prefix.as_bytes();
        let suffix_bytes = suffix.as_bytes();
        let mut body = Vec::with_capacity(prefix_bytes.len() + file_data.len() + suffix_bytes.len());
        body.extend_from_slice(prefix_bytes);
        body.extend_from_slice(file_data);
        body.extend_from_slice(suffix_bytes);

        let ct = content_type.as_deref().unwrap_or("application/octet-stream");
        // Route the out-of-band upload through the gateway's rate-limit and
        // pause-gate controls (single non-retrying POST to the external URL).
        let response = self.gateway().execute_upload(url, ct, body).await.map_err(WriteError::Http)?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(WriteError::Api {
                status: status.as_u16(),
                message: format!("File upload failed: {body}"),
            });
        }
        Ok(())
    }

    /// Registers a completed upload with the Zotero API.
    ///
    /// Sends a POST to `/{libraryType}/{libraryId}/items/{itemKey}/file` with
    /// `upload=<uploadKey>` and `If-None-Match: *`.
    ///
    /// Returns the `Last-Modified-Version` header from the response, when present.
    async fn register_upload(&self, item_key: &str, upload_key: &str) -> Result<Option<i64>, WriteError> {
        let ik = key::<types::AuthorizeFileUploadItemKey>(item_key)?;
        let register_request = types::FileUploadAuthRequest {
            upload: Some(upload_key.to_owned()),
            ..Default::default()
        };
        let registered = self
            .raw_call(RequestClass::post(), |r| {
                let ik = ik.clone();
                let register_request = register_request.clone();
                async move {
                    r.sdk
                        .authorize_file_upload()
                        .library_type(r.lt)
                        .library_id(r.id)
                        .item_key(ik)
                        .if_none_match("*")
                        .zotero_api_key(r.api_key)
                        .zotero_api_version(3)
                        .body(register_request)
                        .send()
                        .await
                }
            })
            .await;
        match registered {
            Ok(rv) => Ok(extract_version(rv.headers())),
            // Zotero answers a registration with 204 No Content, which the generated operation
            // (typed by its 200 authorization answer) reports as an unexpected response.
            Err(ProgenitorError::UnexpectedResponse(response)) if response.status().as_u16() == 204 => {
                Ok(extract_version(response.headers()))
            }
            Err(error) => Err(map_write_error(error, item_key, 0)),
        }
    }
}

// --- Cursor/helpers shared across read and write surfaces ---

/// Encodes a pagination offset as an opaque hex cursor.
pub(crate) fn encode_cursor(offset: u64) -> String {
    hex::encode(offset.to_string())
}

/// Decodes an opaque hex cursor back into a pagination offset.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    let Some(cursor) = cursor else {
        return Ok(0);
    };
    hex::decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| ZoteroApiError::Config("invalid pagination cursor".to_owned()).into())
}

/// Builds a Zotero tag query string from `tags_all` and `tags_any` filters.
///
/// - `tags_all` items are joined with ` & ` (AND)
/// - `tags_any` items are joined with ` || ` (OR)
/// - Both are combined with ` & ` (AND between the two groups)
pub(crate) fn build_tag_query(tags_all: &[String], tags_any: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !tags_all.is_empty() {
        parts.push(tags_all.join(" & "));
    }
    if !tags_any.is_empty() {
        parts.push(tags_any.join(" || "));
    }
    parts.join(" & ")
}

/// Builds a Zotero item-type query string from a list of item types.
///
/// Multiple types are joined with ` || ` (OR).
pub(crate) fn build_item_type_query(item_types: &[String]) -> String {
    item_types.join(" || ")
}

// --- Helpers ---

/// Maps a progenitor [`Error<()>`] to a [`ZoteroApiError`].
///
/// Error responses with an HTTP status (e.g. 404 Not Found) map to
/// [`ZoteroApiError::Api`]; transport-level and request-construction errors
/// map to [`ZoteroApiError::Http`] or [`ZoteroApiError::Config`].
pub(crate) fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
    if let Some(status) = e.status() {
        let wait = crate::zotero::client::error_headers(&e)
            .and_then(crate::zotero::client::retry_after_header)
            .map(|wait| format!("; Zotero asks to wait {} s before retrying (Retry-After)", wait.as_secs()))
            .unwrap_or_default();
        return ZoteroApiError::Api {
            status: status.as_u16(),
            message: format!("Zotero API returned {status}{wait}"),
        };
    }
    match e {
        ProgenitorError::CommunicationError(e) => ZoteroApiError::Http(e),
        ProgenitorError::InvalidUpgrade(e) => ZoteroApiError::Http(e),
        ProgenitorError::ResponseBodyError(e) => ZoteroApiError::Http(e),
        ProgenitorError::InvalidRequest(msg) => ZoteroApiError::Config(msg),
        // Laboro's only `Custom` error: a local write session could not renew its key after a 401
        // (`ZoteroService::raw_call`); the message says why (a denial names the web override).
        ProgenitorError::Custom(msg) => ZoteroApiError::Api {
            status: 401,
            message: msg,
        },
        // These variants have status codes and should have been handled above,
        // but we map them defensively.
        ProgenitorError::ErrorResponse(_) => {
            ZoteroApiError::Config("unexpected error response without status code".into())
        }
        ProgenitorError::UnexpectedResponse(_) => {
            ZoteroApiError::Config("unexpected response without status code".into())
        }
        ProgenitorError::InvalidResponsePayload(_, _) => ZoteroApiError::Config("invalid response payload".into()),
    }
}

/// Reads a file's contents into a `Vec<u8>`, using `spawn_blocking` to avoid
/// blocking the async runtime.
///
/// Shared by `attach_file` and `replace_file` — both need to read a host-local
/// file before computing its MD5 and uploading it.
pub(crate) async fn read_file_blocking(file_path: &str) -> Result<Vec<u8>, WriteError> {
    let file_path_owned = file_path.to_owned();
    tokio::task::spawn_blocking(move || std::fs::read(&file_path_owned))
        .await
        .map_err(|e| WriteError::Config(format!("failed to join file read task: {e}")))?
        .map_err(|e| WriteError::Config(format!("failed to read file {file_path}: {e}")))
}

/// Extracts the filename from a path, returning an error if the path has no
/// file name component.
///
/// Shared by `attach_file` and `replace_file`.
pub(crate) fn filename_from_path(file_path: &str) -> Result<&str, WriteError> {
    std::path::Path::new(file_path)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| WriteError::Config(format!("cannot extract filename from path: {file_path}")))
}

/// Computes the current Unix epoch time in milliseconds.
///
/// Shared by `attach_file` and `replace_file` for the `mtime` upload parameter.
pub(crate) fn current_mtime_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Computes the MD5 hash of a byte slice and returns it as a lowercase hex string.
///
/// Used by the Zotero file upload protocol — the authorization request requires
/// the MD5 of the file content.
pub(crate) fn compute_md5_hex(data: &[u8]) -> String {
    use md5::{Digest, Md5};
    // `hex::encode` produces the same lowercase two-digit-per-byte form as a
    // manual fold, without per-byte String formatting (the `hex` crate is an
    // existing direct dependency).
    hex::encode(Md5::digest(data))
}

/// Determines a MIME content type from a filename extension.
///
/// A simple match on common file types — no new dependency needed for this.
/// Falls back to `application/octet-stream` for unknown extensions.
pub(crate) fn mime_type_from_extension(filename: &str) -> &'static str {
    let ext = filename.rsplit('.').next().map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "txt" => "text/plain",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "rtf" => "application/rtf",
        "odt" => "application/vnd.oasis.opendocument.text",
        "epub" => "application/epub+zip",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "tiff" | "tif" => "image/tiff",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Extracts the created item key from a [`types::MultiWriteResponse`].
///
/// The `success` field maps the array index (as a string) to the created item
/// key. We send exactly one item, so we look up index `"0"`.
///
/// Returns an error if the create failed (present in the `failed` map) or if
/// the success entry is missing.
pub(crate) fn extract_created_key(response: &types::MultiWriteResponse) -> Result<String, WriteError> {
    created_key_at(response, 0)
}

/// The created key of the object at `index` of a multi-object create (see [`extract_created_key`]).
pub(crate) fn created_key_at(response: &types::MultiWriteResponse, index: usize) -> Result<String, WriteError> {
    let index = index.to_string();
    if let Some(failure) = response.failed.get(&index) {
        let msg = failure.message.as_deref().unwrap_or("unknown error");
        return Err(WriteError::Api {
            status: 200,
            message: format!("Item creation failed: {msg}"),
        });
    }
    response.success.get(&index).map(|s| s.to_owned()).ok_or_else(|| WriteError::Api {
        status: 200,
        message: "Missing item key in create response success field".into(),
    })
}

/// Maps a progenitor error to a [`WriteError`]: a 412 becomes [`WriteError::Conflict`] (with the
/// server's current version when present); everything else follows [`map_progenitor_error`].
pub(crate) fn map_write_error(e: ProgenitorError<()>, item_key: &str, expected_version: i64) -> WriteError {
    if e.status().is_some_and(|s| s.as_u16() == 412) {
        return WriteError::Conflict {
            item_key: item_key.to_owned(),
            expected_version,
            server_version: extract_error_version(&e),
        };
    }
    map_progenitor_error(e).into()
}

/// Extracts the `Last-Modified-Version` header from a progenitor error.
///
/// The 412 response may include the current version in the
/// `Last-Modified-Version` header, allowing the caller to retry with the
/// correct version.
pub(crate) fn extract_error_version<T>(e: &ProgenitorError<T>) -> Option<i64> {
    crate::zotero::client::error_headers(e).and_then(extract_version)
}

/// Generates a 32-character lowercase-hex `Zotero-Write-Token` for unversioned writes, unique per
/// write attempt (the server deduplicates on the token value, so it only needs to be unique).
pub(crate) fn generate_write_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
mod helper_tests;
#[cfg(test)]
mod tests;
