//! Generic Zotero service shell shared by read and write workflows.

use base64::Engine as _;
use progenitor_client::{Error as ProgenitorError, ResponseValue};
use std::num::NonZeroU64;

use crate::integrations::{ZoteroApiError, ZoteroConfig, extract_total_results, extract_version, parse_library_type};
use crate::zotero::client::RequestClass;
use crate::zotero::contracts::{
    AttachmentSelectionMode, FulltextMode, ItemBundle, ReadError, VersionedResponse, WriteError, WriteOutcome,
    WriteOutcomeStatus, WriteResult, WriteToken,
};
use crate::zotero::driver::{ReadCapable, TransportClient, WriteCapable};
use crate::zotero::generated::zotero_web::{self, types};
use crate::zotero::indexing_source::ServerId;

/// Default page size when the caller does not specify a limit.
pub(crate) const DEFAULT_PAGE_SIZE: usize = 50;

/// Maximum page size allowed by the Zotero API.
pub(crate) const MAX_PAGE_SIZE: usize = 100;

use crate::zotero::contracts::{CollectionListParams, SearchParams, TagListParams};

/// A generic Zotero service backed by a typed transport client.
///
/// `TClient` is a [`LocalClient<Validated>`][crate::zotero::driver::LocalClient]
/// or [`RemoteClient<Authenticated>`][crate::zotero::driver::RemoteClient],
/// whose capability traits bound which methods are visible on this instance.
#[derive(Clone)]
pub struct ZoteroService<TClient> {
    /// The typed transport client through which all requests execute.
    pub(crate) client: TClient,
    /// Active library type (`"users"` or `"groups"`).
    pub(crate) library_type: String,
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
            library_type: config.library_type.clone(),
            library_id,
            api_key: config.api_key().map(|s| s.to_owned()),
        }
    }

    /// Converts a generated response value into a [`VersionedResponse`],
    /// extracting the Zotero library version and total-results headers.
    pub(crate) fn versioned<T>(rv: zotero_web::ResponseValue<T>) -> VersionedResponse<T> {
        let library_version = extract_version(rv.headers());
        let total_results = extract_total_results(rv.headers());
        let server_id = crate::integrations::server_id_from(rv.headers()).map(ServerId);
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

impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient,
{
    /// The shared execution-gateway client for this service's transport.
    pub(crate) fn gateway(&self) -> &crate::zotero::client::Client {
        self.client.inner()
    }

    /// Returns the API key, or an empty string when the transport needs none.
    fn api_key_or_empty(&self) -> &str {
        self.api_key.as_deref().unwrap_or("")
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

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
    #[allow(dead_code)]
    pub async fn get_item_children(&self, item_key: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                async move {
                    sdk.list_item_children()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

        Ok(Self::versioned(rv))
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                async move {
                    let mut builder = sdk
                        .list_item_children()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_version(3);
                    if let Some(it) = item_type_filter {
                        builder = builder.item_type(it);
                    }
                    builder.send().await
                }
            })
            .await
            .map_err(map_progenitor_error)?;
        Ok(Self::versioned(rv))
    }

    /// Performs a Zotero-native metadata search for items.
    ///
    /// This is the local-API `q` search, distinct from semantic retrieval
    /// (Qdrant) — see `ARCHITECTURE.md` invariant #8.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn search_items(&self, query: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    sdk.list_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .q(query)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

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
        let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
        let start = decode_cursor(params.cursor)?;

        // Build the tag query string from tags_all and tags_any.
        let tag_query = build_tag_query(params.tags_all, params.tags_any);
        let item_type_query = build_item_type_query(params.item_types);

        // Route through collection-scoped endpoint if at least one collection key is given.
        if !params.collection_keys.is_empty() {
            let ck = &params.collection_keys[0];
            let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
            let ck_enum: types::ListCollectionItemsCollectionKey =
                ck.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {ck}")))?;

            let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
            let qmode = params.qmode;
            let sort_field = params.sort_field;
            let sort_direction = params.sort_direction;
            let query = params.query;
            let sdk = self.gateway().sdk().clone();
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let lt = lt;
                    let ck_enum = ck_enum.clone();
                    let item_type_query = item_type_query.clone();
                    let tag_query = tag_query.clone();
                    async move {
                        let mut builder = sdk
                            .list_collection_items()
                            .library_type(lt)
                            .library_id(self.library_id)
                            .collection_key(ck_enum)
                            .q(query)
                            .limit(page_limit)
                            .start(start)
                            .zotero_api_version(3);

                        if let Some(qmode) = qmode {
                            builder = builder.qmode(qmode);
                        }
                        if !item_type_query.is_empty() {
                            builder = builder.item_type(&item_type_query);
                        }
                        if !tag_query.is_empty() {
                            builder = builder.tag(&tag_query);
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
                .await
                .map_err(map_progenitor_error)?;
            return Ok(Self::versioned(rv));
        }

        // Default: use the /items endpoint (no collection filter).
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
        let qmode = params.qmode;
        let sort_field = params.sort_field;
        let sort_direction = params.sort_direction;
        let include_trashed = params.include_trashed;
        let query = params.query;
        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let item_type_query = item_type_query.clone();
                let tag_query = tag_query.clone();
                async move {
                    let mut builder = sdk
                        .list_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .q(query)
                        .limit(page_limit)
                        .start(start)
                        .zotero_api_version(3);

                    if let Some(qmode) = qmode {
                        builder = builder.qmode(qmode);
                    }
                    if !item_type_query.is_empty() {
                        builder = builder.item_type(&item_type_query);
                    }
                    if !tag_query.is_empty() {
                        builder = builder.tag(&tag_query);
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
            .await
            .map_err(map_progenitor_error)?;
        Self::versioned_items(rv)
    }

    /// Lists all collections in the library.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn list_collections(&self) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    sdk.list_collections()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

        Self::versioned_collections(rv)
    }

    /// Lists collections with pagination support.
    ///
    /// Used by the `zotero_list_collections` MCP tool. Supports cursor-based
    /// pagination via the `Total-Results` header.
    pub(crate) async fn list_collections_paged(
        &self,
        params: &CollectionListParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
        let start = decode_cursor(params.cursor)?;

        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);

        // root_collection_key is not a direct query parameter on /collections.
        // The Zotero API uses /collections/<key>/collections for sub-collections.
        // For v1, we list all collections and let the caller filter client-side.
        // (The MCP handler adds a warning if root_collection_key is set.)

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    sdk.list_collections()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .limit(page_limit)
                        .start(start)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;
        Self::versioned_collections(rv)
    }

    /// Lists the items in a collection.
    ///
    /// Uses the active library identity stored in the service.
    ///
    /// Used by `zotero_list_collections` with scope expansion (group 2).
    #[allow(dead_code)]
    pub async fn get_collection_items(
        &self,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ck: types::ListCollectionItemsCollectionKey = collection_key
            .try_into()
            .map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {collection_key}")))?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ck = ck.clone();
                async move {
                    sdk.list_collection_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .collection_key(ck)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

        Ok(Self::versioned(rv))
    }

    /// Lists all tags in the library.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn list_tags(&self) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    sdk.list_tags().library_type(lt).library_id(self.library_id).zotero_api_version(3).send().await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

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
        let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
        let start = decode_cursor(params.cursor)?;

        // Route through collection-scoped endpoint if a collection key is given.
        if let Some(ck) = params.collection_key {
            let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
            let ck_enum: types::ListCollectionTagsCollectionKey =
                ck.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {ck}")))?;

            let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);

            // Note: ListCollectionTags does not support q/prefix filtering.
            // Prefix filtering is applied client-side by the caller if needed.

            let sdk = self.gateway().sdk().clone();
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let lt = lt;
                    let ck_enum = ck_enum.clone();
                    async move {
                        sdk.list_collection_tags()
                            .library_type(lt)
                            .library_id(self.library_id)
                            .collection_key(ck_enum)
                            .limit(page_limit)
                            .start(start)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            return Ok(Self::versioned(rv));
        }

        // Default: use the /tags endpoint.
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
        let prefix = params.prefix;
        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    let mut builder = sdk
                        .list_tags()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .limit(page_limit)
                        .start(start)
                        .zotero_api_version(3);

                    if let Some(prefix) = prefix {
                        builder = builder.q(prefix);
                    }

                    builder.send().await
                }
            })
            .await
            .map_err(map_progenitor_error)?;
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::GetItemFulltextItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item_fulltext()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

        Ok(Self::versioned(rv))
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::PatchItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let patch = patch.clone();
                async move {
                    sdk.patch_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, item_key, version).await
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let items = vec![item];

        // Generate a write token for unversioned creates to prevent duplicates.
        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let items = items.clone();
                let write_token = write_token.clone();
                async move {
                    let mut builder = sdk
                        .create_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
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
            .await;

        // For creates, the "expected version" is the library version if supplied.
        // The response body carries the created item key — see handle_create_result.
        self.handle_create_result(result, library_version.unwrap_or(0)).await
    }

    /// Deletes an item via DELETE.
    ///
    /// The `version` parameter is forwarded as `If-Unmodified-Since-Version`.
    /// If the item changed since that version, the Zotero API returns 412 and
    /// this method returns [`WriteError::Conflict`].
    ///
    /// Uses the active library identity stored in the service.
    pub async fn delete_item(&self, item_key: &str, version: i64) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::DeleteItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let request_class = RequestClass::delete(true);
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.delete_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, item_key, version).await
    }

    /// Handles the result of a progenitor-generated write method call.
    ///
    /// On success, extracts `Last-Modified-Version` from the response headers.
    /// On 412, maps to [`WriteError::Conflict`] with the server's current
    /// version if available. On other errors, maps to the appropriate
    /// [`WriteError`] variant.
    ///
    /// Used for PATCH and DELETE (which return 204 No Content — the response
    /// body is not needed). For creates (POST), use [`handle_create_result`]
    /// which extracts the created item key from the response body.
    async fn handle_write_result<T>(
        &self,
        result: Result<ResponseValue<T>, ProgenitorError>,
        item_key: &str,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        match result {
            Ok(rv) => {
                let new_version = extract_version(rv.headers()).ok_or_else(|| WriteError::Api {
                    status: 200,
                    message: "Missing Last-Modified-Version header in success response".into(),
                })?;
                Ok(WriteResult {
                    item_key: item_key.to_owned(),
                    new_version,
                })
            }
            Err(e) => Err(map_write_error(e, item_key, expected_version)),
        }
    }

    /// Handles the result of a create (POST) operation.
    ///
    /// Unlike PATCH/DELETE (which return 204), a create returns 200 with a
    /// [`types::MultiWriteResponse`] body. The `success` field maps the array
    /// index to the created item key — we extract index `"0"` (we always send
    /// exactly one item).
    async fn handle_create_result(
        &self,
        result: Result<ResponseValue<types::MultiWriteResponse>, ProgenitorError<()>>,
        expected_version: i64,
    ) -> Result<WriteResult, WriteError> {
        match result {
            Ok(rv) => {
                let new_version = extract_version(rv.headers()).ok_or_else(|| WriteError::Api {
                    status: 200,
                    message: "Missing Last-Modified-Version header in success response".into(),
                })?;
                let response = rv.into_inner();
                let item_key = extract_created_key(&response)?;
                Ok(WriteResult {
                    item_key,
                    new_version,
                })
            }
            Err(e) => Err(map_write_error(e, "new-item", expected_version)),
        }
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
        operations: &[crate::zotero::contracts::ItemOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_item_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single item operation.
    async fn execute_item_operation(
        &self,
        op: &crate::zotero::contracts::ItemOperation,
        options: &crate::zotero::contracts::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::zotero::contracts::ItemOperation::CreateItem {
                item,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_item", None);
                }
                // The item is a raw JSON value — convert to ItemData for the
                // typed API, or use raw HTTP if it contains fields not in ItemData.
                match self.create_item_from_json(item.clone(), options.expected_library_version).await {
                    Ok(r) => WriteOutcome::success("create_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_item", "new-item", &e),
                }
            }
            crate::zotero::contracts::ItemOperation::PatchItem {
                item_key,
                expected_version,
                changes,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("patch_item", Some(item_key.clone()));
                }
                match self.raw_patch_item(item_key, *expected_version, &changes.fields).await {
                    Ok(r) => WriteOutcome::success("patch_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("patch_item", item_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::TrashItem {
                item_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_item", Some(item_key.clone()));
                }
                match self.delete_item(item_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_item", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_item", item_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::CreateNote {
                parent_item_key,
                note_html,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_note", Some(parent_item_key.clone()));
                }
                match self.create_note(parent_item_key, note_html, options.expected_library_version).await {
                    Ok(r) => WriteOutcome::success("create_note", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_note", parent_item_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::PatchNote {
                note_key,
                expected_version,
                note_html,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("patch_note", Some(note_key.clone()));
                }
                match self.patch_note(note_key, *expected_version, note_html).await {
                    Ok(r) => WriteOutcome::success("patch_note", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("patch_note", note_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::UpdateTags {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_tags", Some(item_key.clone()));
                }
                match self
                    .update_tags(item_key, *expected_version, add.as_deref(), remove.as_deref(), set.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("update_tags", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_tags", item_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::UpdateRelations {
                item_key,
                expected_version,
                add,
                remove,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_relations", Some(item_key.clone()));
                }
                match self.update_relations(item_key, *expected_version, add.as_deref(), remove.as_deref()).await {
                    Ok(r) => WriteOutcome::success("update_relations", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_relations", item_key, &e),
                }
            }
            crate::zotero::contracts::ItemOperation::UpdateCollections {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("update_collections", Some(item_key.clone()));
                }
                match self
                    .update_collections(item_key, *expected_version, add.as_deref(), remove.as_deref(), set.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("update_collections", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("update_collections", item_key, &e),
                }
            }
        }
    }

    /// Executes a batch of collection operations, returning per-operation outcomes.
    pub(crate) async fn execute_collection_operations(
        &self,
        operations: &[crate::zotero::contracts::CollectionOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_collection_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single collection operation.
    async fn execute_collection_operation(
        &self,
        op: &crate::zotero::contracts::CollectionOperation,
        options: &crate::zotero::contracts::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::zotero::contracts::CollectionOperation::CreateCollection {
                name,
                parent_collection_key,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("create_collection", None);
                }
                match self
                    .create_collection(name, parent_collection_key.as_deref(), options.expected_library_version)
                    .await
                {
                    Ok(r) => WriteOutcome::success("create_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("create_collection", "new-collection", &e),
                }
            }
            crate::zotero::contracts::CollectionOperation::RenameCollection {
                collection_key,
                expected_version,
                name,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("rename_collection", Some(collection_key.clone()));
                }
                match self.rename_collection(collection_key, *expected_version, name).await {
                    Ok(r) => WriteOutcome::success("rename_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("rename_collection", collection_key, &e),
                }
            }
            crate::zotero::contracts::CollectionOperation::ReparentCollection {
                collection_key,
                expected_version,
                parent_collection_key,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("reparent_collection", Some(collection_key.clone()));
                }
                match self
                    .reparent_collection(collection_key, *expected_version, parent_collection_key.as_deref())
                    .await
                {
                    Ok(r) => WriteOutcome::success("reparent_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("reparent_collection", collection_key, &e),
                }
            }
            crate::zotero::contracts::CollectionOperation::TrashCollection {
                collection_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_collection", Some(collection_key.clone()));
                }
                match self.trash_collection(collection_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_collection", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_collection", collection_key, &e),
                }
            }
        }
    }

    /// Executes a batch of attachment operations, returning per-operation outcomes.
    pub(crate) async fn execute_attachment_operations(
        &self,
        operations: &[crate::zotero::contracts::AttachmentOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        let mut results = Vec::with_capacity(operations.len());
        for op in operations {
            let outcome = self.execute_attachment_operation(op, options).await;
            let is_error = matches!(outcome.status, WriteOutcomeStatus::Error);
            results.push(outcome);
            if options.atomic && is_error {
                break;
            }
        }
        results
    }

    /// Executes a single attachment operation.
    async fn execute_attachment_operation(
        &self,
        op: &crate::zotero::contracts::AttachmentOperation,
        options: &crate::zotero::contracts::WriteOptions,
    ) -> WriteOutcome {
        match op {
            crate::zotero::contracts::AttachmentOperation::AttachFile {
                parent_item_key,
                file_path,
                title,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("attach_file", Some(parent_item_key.clone()));
                }
                match self
                    .attach_file(parent_item_key, file_path, title.as_deref(), options.expected_library_version)
                    .await
                {
                    Ok(r) => WriteOutcome::success("attach_file", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("attach_file", parent_item_key, &e),
                }
            }
            crate::zotero::contracts::AttachmentOperation::ReplaceFile {
                attachment_key,
                expected_version,
                file_path,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("replace_file", Some(attachment_key.clone()));
                }
                match self.replace_file(attachment_key, *expected_version, file_path).await {
                    Ok(r) => WriteOutcome::success("replace_file", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("replace_file", attachment_key, &e),
                }
            }
            crate::zotero::contracts::AttachmentOperation::TrashAttachment {
                attachment_key,
                expected_version,
            } => {
                if options.dry_run {
                    return WriteOutcome::dry_run("trash_attachment", Some(attachment_key.clone()));
                }
                match self.delete_item(attachment_key, *expected_version).await {
                    Ok(r) => WriteOutcome::success("trash_attachment", Some(r.item_key), Some(r.new_version)),
                    Err(e) => WriteOutcome::conflict("trash_attachment", attachment_key, &e),
                }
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
        self.raw_create_items(&[note_item], library_version).await
    }

    /// Patches a note's HTML content.
    ///
    /// Uses typed `ItemPatch` through the shared request gateway.
    pub async fn patch_note(
        &self,
        note_key: &str,
        expected_version: i64,
        note_html: &str,
    ) -> Result<WriteResult, WriteError> {
        let patch = serde_json::to_value(types::ItemPatch {
            note: Some(note_html.to_owned()),
            ..Default::default()
        })
        .map_err(|e| WriteError::Config(format!("failed to encode note patch: {e}")))?;
        self.raw_patch_item(note_key, expected_version, &patch).await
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
            let current = self.get_item_web(item_key).await?;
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
        let current = self.get_item_web(item_key).await?;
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
            let current = self.get_item_web(item_key).await?;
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;

        let parent = parent_collection_key.map(|s| types::CollectionDataParentCollection::String(s.to_owned()));
        let collection = types::CollectionData {
            name: name.to_owned(),
            parent_collection: parent,
            ..Default::default()
        };

        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let collection = collection.clone();
                let write_token = write_token.clone();
                async move {
                    let mut builder = sdk
                        .create_collections()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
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
            .await;

        self.handle_create_result(result, library_version.unwrap_or(0)).await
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ck: types::DeleteCollectionCollectionKey = collection_key
            .try_into()
            .map_err(|_| WriteError::Config(format!("invalid collection key: {collection_key}")))?;

        let request_class = RequestClass::delete(true);
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ck = ck.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.delete_collection()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, collection_key, expected_version).await
    }

    /// Patches a collection via PATCH (shared helper).
    async fn patch_collection(
        &self,
        collection_key: &str,
        expected_version: i64,
        patch: types::CollectionPatch,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ck: types::PatchCollectionCollectionKey = collection_key
            .try_into()
            .map_err(|_| WriteError::Config(format!("invalid collection key: {collection_key}")))?;

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ck = ck.clone();
                let api_key = api_key.clone();
                let patch = patch.clone();
                async move {
                    sdk.patch_collection()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .collection_key(ck)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, collection_key, expected_version).await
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
        let md5_hash = compute_md5_hex(&file_data);
        let filesize = file_data.len() as i64;
        let mtime = current_mtime_millis();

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
        let create_result = self.raw_create_items(&[attachment_item], library_version).await?;
        let attachment_key = &create_result.item_key;

        // Step 2: Get upload authorization.
        let auth_response = self.authorize_upload(attachment_key, filename, &md5_hash, filesize, mtime, None).await?;

        // If the file already exists (exists=1), skip upload.
        if auth_response.exists.map(|e| *e == 1).unwrap_or(false) {
            return Ok(create_result);
        }

        // Step 3: Upload file to the returned URL.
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

        // Step 4: Register upload.
        let upload_key = auth_response.upload_key.ok_or_else(|| WriteError::Api {
            status: 200,
            message: "Upload authorization response missing uploadKey".into(),
        })?;
        self.register_upload(attachment_key, &upload_key).await?;

        Ok(create_result)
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(rv.into_inner().data.md5.filter(|s| !s.is_empty())),
            Err(e) => {
                if e.status().map(|s| s.as_u16()) == Some(412) {
                    return Err(WriteError::Conflict {
                        item_key: item_key.to_owned(),
                        expected_version,
                        server_version: extract_error_version(&e),
                    });
                }
                Err(map_write_error(e, item_key, expected_version))
            }
        }
    }

    // =====================================================================
    // Internal helpers (raw HTTP, file upload protocol)
    // =====================================================================

    /// Fetches an item via the web API (for incremental updates in write flows).
    ///
    /// This is used by `update_tags`, `update_relations`, and `update_collections`
    /// to fetch the current item state before computing incremental changes.
    /// Reads through the web API (not local) because this is part of a write flow.
    async fn get_item_web(&self, item_key: &str) -> Result<types::Item, WriteError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(rv.into_inner()),
            Err(e) => Err(map_write_error(e, item_key, 0)),
        }
    }

    /// Creates items via typed POST through the gateway.
    async fn raw_create_items(
        &self,
        items: &[types::ItemData],
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let write_token = if library_version.is_none() {
            Some(generate_write_token())
        } else {
            None
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key_or_empty().to_owned();
        let items = items.to_vec();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let api_key = api_key.clone();
                let write_token = write_token.clone();
                let items = items.clone();
                async move {
                    let mut builder = sdk
                        .create_items()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .zotero_api_key(api_key)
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
            .await;

        self.handle_create_result(result, library_version.unwrap_or(0)).await
    }

    /// Patches an item via typed PATCH through the gateway.
    async fn raw_patch_item(
        &self,
        item_key: &str,
        expected_version: i64,
        patch: &serde_json::Value,
    ) -> Result<WriteResult, WriteError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::PatchItemItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;
        let patch_body = serde_json::from_value::<types::ItemPatch>(patch.clone())
            .map_err(|e| WriteError::Config(format!("invalid item patch payload: {e}")))?;

        let request_class = RequestClass::patch(true);
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let patch_body = patch_body.clone();
                async move {
                    sdk.patch_item()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_unmodified_since_version(expected_version)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(patch_body)
                        .send()
                        .await
                }
            })
            .await;

        self.handle_write_result(result, item_key, expected_version).await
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::AuthorizeFileUploadItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let auth_request = types::FileUploadAuthRequest {
            filename: Some(filename.to_owned()),
            filesize: Some(filesize),
            md5: Some(md5.to_owned()),
            mtime: Some(mtime),
            ..Default::default()
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key_or_empty().to_owned();
        let existing_md5 = existing_md5.map(str::to_owned);
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let auth_request = auth_request.clone();
                let existing_md5 = existing_md5.clone();
                async move {
                    let mut builder = sdk
                        .authorize_file_upload()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(auth_request);

                    if let Some(existing) = existing_md5.as_deref() {
                        builder = builder.if_match(existing);
                    } else {
                        builder = builder.if_none_match("*");
                    }

                    builder.send().await
                }
            })
            .await;
        match result {
            Ok(rv) => Ok(rv.into_inner()),
            Err(e) => Err(map_write_error(e, item_key, 0)),
        }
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
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(WriteError::Config)?;
        let ik: types::AuthorizeFileUploadItemKey =
            item_key.try_into().map_err(|_| WriteError::Config(format!("invalid item key: {item_key}")))?;

        let register_request = types::FileUploadAuthRequest {
            upload: Some(upload_key.to_owned()),
            ..Default::default()
        };

        let request_class = RequestClass::post();
        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.gateway().sdk().clone();
        let result = self
            .gateway()
            .execute(request_class, move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                let register_request = register_request.clone();
                async move {
                    sdk.authorize_file_upload()
                        .library_type(lt)
                        .library_id(self.library_id)
                        .item_key(ik)
                        .if_none_match("*")
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .body(register_request)
                        .send()
                        .await
                }
            })
            .await;

        match result {
            Ok(rv) => Ok(extract_version(rv.headers())),
            Err(e) => Err(map_write_error(e, item_key, 0)),
        }
    }
}

// --- Cursor/helpers shared across read and write surfaces ---

/// Encodes a pagination offset as an opaque base64 cursor.
pub(crate) fn encode_cursor(offset: u64) -> String {
    base64::engine::general_purpose::STANDARD.encode(offset.to_string())
}

/// Decodes an opaque base64 cursor back into a pagination offset.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    match cursor {
        None => Ok(0),
        Some(c) => {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(c)
                .map_err(|e| ZoteroApiError::Config(format!("invalid pagination cursor: {e}")))?;
            let s = String::from_utf8(decoded)
                .map_err(|e| ZoteroApiError::Config(format!("invalid pagination cursor: {e}")))?;
            s.parse::<u64>()
                .map_err(|e| ZoteroApiError::Config(format!("invalid pagination cursor: {e}")))
                .map_err(ReadError::from)
        }
    }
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

/// Parses a library ID string into an `i64`.
///
/// The local API uses `0` for the locally logged-in user. The MCP tool
/// parameters accept strings for flexibility; this helper converts at the
/// service boundary.
pub(crate) fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    s.parse::<i64>().map_err(|_| ZoteroApiError::Config(format!("invalid library ID (not a number): {s}")))
}

/// Maps a progenitor [`Error<()>`] to a [`ZoteroApiError`].
///
/// Error responses with an HTTP status (e.g. 404 Not Found) map to
/// [`ZoteroApiError::Api`]; transport-level and request-construction errors
/// map to [`ZoteroApiError::Http`] or [`ZoteroApiError::Config`].
pub(crate) fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
    if let Some(status) = e.status() {
        return ZoteroApiError::Api {
            status: status.as_u16(),
            message: format!("Zotero API returned {status}"),
        };
    }
    match e {
        ProgenitorError::CommunicationError(e) => ZoteroApiError::Http(e),
        ProgenitorError::InvalidUpgrade(e) => ZoteroApiError::Http(e),
        ProgenitorError::ResponseBodyError(e) => ZoteroApiError::Http(e),
        ProgenitorError::InvalidRequest(msg) => ZoteroApiError::Config(msg),
        ProgenitorError::Custom(msg) => ZoteroApiError::Config(msg),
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

// FIX: I should use some external dependency for this!!! <19-08-2026>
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
    if let Some(failure) = response.failed.get("0") {
        let msg = failure.message.as_deref().unwrap_or("unknown error");
        return Err(WriteError::Api {
            status: 200,
            message: format!("Item creation failed: {msg}"),
        });
    }
    response.success.get("0").map(|s| s.to_owned()).ok_or_else(|| WriteError::Api {
        status: 200,
        message: "Missing item key in create response success field".into(),
    })
}

/// Maps a progenitor error to a [`WriteError`].
///
/// Shared by [`ZoteroWriteService::handle_write_result`] and
/// [`ZoteroWriteService::handle_create_result`]. A 412 response maps to
/// [`WriteError::Conflict`]; other status codes map to [`WriteError::Api`];
/// transport-level errors (no status) map via [`map_progenitor_error`].
pub(crate) fn map_write_error<T>(e: ProgenitorError<T>, item_key: &str, expected_version: i64) -> WriteError {
    if let Some(status) = e.status() {
        if status.as_u16() == 412 {
            let server_version = extract_error_version(&e);
            return WriteError::Conflict {
                item_key: item_key.to_owned(),
                expected_version,
                server_version,
            };
        }
        let message = format!("Zotero API returned {status}");
        return WriteError::Api {
            status: status.as_u16(),
            message,
        };
    }
    map_write_progenitor_error(e)
}

/// Extracts the `Last-Modified-Version` header from a progenitor error.
///
/// The 412 response may include the current version in the
/// `Last-Modified-Version` header, allowing the caller to retry with the
/// correct version.
pub(crate) fn extract_error_version<T>(e: &ProgenitorError<T>) -> Option<i64> {
    match e {
        ProgenitorError::ErrorResponse(rv) => extract_version(rv.headers()),
        ProgenitorError::UnexpectedResponse(response) => extract_version(response.headers()),
        _ => None,
    }
}

/// Maps a progenitor error (without a status code) to a [`WriteError`].
///
/// This handles transport errors and invalid-request errors that don't have
/// an HTTP status.
pub(crate) fn map_write_progenitor_error<T>(e: ProgenitorError<T>) -> WriteError {
    match e {
        ProgenitorError::CommunicationError(e) => WriteError::Http(e),
        ProgenitorError::InvalidUpgrade(e) => WriteError::Http(e),
        ProgenitorError::ResponseBodyError(e) => WriteError::Http(e),
        ProgenitorError::InvalidRequest(msg) => WriteError::Config(msg),
        ProgenitorError::Custom(msg) => WriteError::Config(msg),
        // These variants have status codes and should have been handled
        // earlier, but we map them defensively.
        ProgenitorError::ErrorResponse(_) => WriteError::Config("unexpected error response without status code".into()),
        ProgenitorError::UnexpectedResponse(_) => WriteError::Config("unexpected response without status code".into()),
        ProgenitorError::InvalidResponsePayload(_, _) => WriteError::Config("invalid response payload".into()),
    }
}

/// Generates a 32-character `Zotero-Write-Token` for unversioned writes.
///
/// The token is derived from the current time and process ID. It is not
/// cryptographically random, but it is sufficient for preventing duplicate
/// writes from retries — the Zotero API deduplicates based on the token
/// value, not its entropy.
///
/// This avoids adding a `rand` dependency; the token only needs to be unique
/// per write attempt, not unpredictable.
///
/// The returned [`WriteToken`] is a newtype so its 32-char hex shape is
/// guaranteed at construction rather than re-checked by tests at each use.
pub(crate) fn generate_write_token() -> WriteToken {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);

    let mut h1 = DefaultHasher::new();
    now.hash(&mut h1);
    std::process::id().hash(&mut h1);
    let part1 = h1.finish();

    let mut h2 = DefaultHasher::new();
    (now ^ 0xDEADBEEF).hash(&mut h2);
    (std::process::id() as u128 ^ 0xCAFEBABE).hash(&mut h2);
    let part2 = h2.finish();

    WriteToken::from_well_formed(format!("{part1:016x}{part2:016x}"))
}

#[cfg(test)]
mod helper_tests {
    use crate::integrations::{ZoteroApiError, parse_library_type};
    use crate::zotero::generated::zotero_web::types;

    use super::{
        build_item_type_query, build_tag_query, compute_md5_hex, extract_created_key, extract_error_version,
        map_progenitor_error, map_write_error, map_write_progenitor_error, mime_type_from_extension,
    };
    use progenitor_client::Error as ProgenitorError;

    #[test]
    fn map_progenitor_error_config_variants() {
        // Non-HTTP progenitor errors normalize to `ZoteroApiError::Config`,
        // carrying the transport-level message through for diagnostics.
        let cases: &[fn() -> ProgenitorError<()>] = &[
            || ProgenitorError::InvalidRequest("bad request".into()),
            || ProgenitorError::Custom("custom error".into()),
        ];
        for make in cases {
            let mapped = map_progenitor_error(make());
            match mapped {
                ZoteroApiError::Config(msg) => assert!(
                    msg.contains("request") || msg.contains("error"),
                    "config message should carry the transport detail: {msg}"
                ),
                other => panic!("expected Config variant, got {other:?}"),
            }
        }
    }

    #[test]
    fn map_write_progenitor_error_config_variants() {
        let cases: &[fn() -> ProgenitorError<()>] = &[
            || ProgenitorError::InvalidRequest("bad request".into()),
            || ProgenitorError::Custom("custom error".into()),
        ];
        for make in cases {
            let mapped = map_write_progenitor_error(make());
            match mapped {
                crate::zotero::contracts::WriteError::Config(msg) => assert!(
                    msg.contains("request") || msg.contains("error"),
                    "config message should carry the transport detail: {msg}"
                ),
                other => panic!("expected WriteError::Config variant, got {other:?}"),
            }
        }
    }

    #[test]
    fn build_tag_query_table() {
        fn tags(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| s.to_string()).collect()
        }
        // (all-tags, any-tags, expected query)
        let cases: &[(&[&str], &[&str], &str)] = &[
            (&[], &[], ""),
            (&["foo", "bar"], &[], "foo & bar"),
            (&[], &["baz", "qux"], "baz || qux"),
            (&["foo"], &["bar", "baz"], "foo & bar || baz"),
        ];
        for (all, any, expected) in cases {
            assert_eq!(build_tag_query(&tags(all), &tags(any)), *expected, "all={all:?} any={any:?}");
        }
    }

    #[test]
    fn build_item_type_query_table() {
        fn types_of(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| s.to_string()).collect()
        }
        assert_eq!(build_item_type_query(&types_of(&[])), "");
        assert_eq!(build_item_type_query(&types_of(&["book", "journalArticle"])), "book || journalArticle");
    }

    #[test]
    fn extract_created_key_scenarios() {
        use crate::zotero::contracts::WriteError;

        // Success at index 0 yields the item key.
        let mut success = types::MultiWriteResponse::default();
        success.success.insert("0".into(), "ABCD1234".into());
        assert_eq!(extract_created_key(&success).expect("index 0 success"), "ABCD1234");

        // A failure at index 0 surfaces as WriteError::Api with the detail message.
        let mut failed = types::MultiWriteResponse::default();
        failed.failed.insert(
            "0".into(),
            types::MultiWriteFailure {
                key: None,
                code: Some(409),
                message: Some("item already exists".into()),
            },
        );
        match extract_created_key(&failed) {
            Err(WriteError::Api {
                status,
                message,
            }) => {
                assert_eq!(status, 200);
                assert!(message.contains("item already exists"), "message: {message}");
            }
            other => panic!("expected Api for failed create, got {other:?}"),
        }

        // No index 0 at all is a missing-key error.
        let empty = types::MultiWriteResponse::default();
        match extract_created_key(&empty) {
            Err(WriteError::Api {
                message,
                ..
            }) => {
                assert!(message.contains("Missing item key"), "message: {message}");
            }
            other => panic!("expected Api for missing key, got {other:?}"),
        }

        // Only a non-zero index must not be accepted.
        let mut nonzero = types::MultiWriteResponse::default();
        nonzero.success.insert("1".into(), "WRONGKEY".into());
        assert!(matches!(extract_created_key(&nonzero), Err(WriteError::Api { .. })));

        // Failure at index 0 takes precedence over a success at index 0.
        let mut precedence = types::MultiWriteResponse::default();
        precedence.success.insert("0".into(), "ABCD1234".into());
        precedence.failed.insert(
            "0".into(),
            types::MultiWriteFailure {
                key: None,
                code: Some(500),
                message: Some("server error".into()),
            },
        );
        assert!(matches!(extract_created_key(&precedence), Err(WriteError::Api { .. })));
    }

    #[test]
    fn map_write_error_without_status_falls_through_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("no status".into());
        let mapped = map_write_error(e, "ITEMKEY", 5);
        match mapped {
            crate::zotero::contracts::WriteError::Config(msg) => {
                assert!(msg.contains("no status"));
            }
            other => panic!("expected WriteError::Config for status-less error, got {other:?}"),
        }
    }

    #[test]
    fn extract_error_version_for_non_response_errors_is_none() {
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("no headers".into());
        assert_eq!(extract_error_version(&e), None);
    }

    #[test]
    fn compute_md5_hex_table() {
        // (input, expected lowercase 32-char hex digest)
        let cases: &[(&[u8], &str)] =
            &[(b"hello", "5d41402abc4b2a76b9719d911017c592"), (b"", "d41d8cd98f00b204e9800998ecf8427e")];
        for (input, expected) in cases {
            let digest = compute_md5_hex(input);
            assert_eq!(digest, *expected, "md5 of {input:?}");
            assert_eq!(digest.len(), 32, "md5 must be 32 chars");
            assert!(digest.chars().all(|c| c.is_ascii_hexdigit()), "md5 must be hex");
        }
    }

    #[test]
    fn mime_type_from_extension_table() {
        // (filename, expected MIME type)
        let cases: &[(&str, &str)] = &[
            ("paper.pdf", "application/pdf"),
            ("page.html", "text/html"),
            ("page.htm", "text/html"),
            ("FILE.PDF", "application/pdf"),             // case-insensitive
            ("file.xyz", "application/octet-stream"),    // unknown -> fallback
            ("noextension", "application/octet-stream"), // no extension -> fallback
        ];
        for (filename, expected) in cases {
            assert_eq!(mime_type_from_extension(filename), *expected, "mime for {filename:?}");
        }
    }

    #[test]
    fn parse_library_type_canonical() {
        let r: types::LibraryType = parse_library_type("users").expect("users should parse");
        assert!(matches!(r, types::LibraryType::Users));
        let r: types::LibraryType = parse_library_type("groups").expect("groups should parse");
        assert!(matches!(r, types::LibraryType::Groups));
        assert!(parse_library_type::<types::LibraryType>("invalid").is_err());
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU32, NonZeroU64};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::integrations::{LAST_MODIFIED_VERSION_HEADER, ZoteroConfig};
    use crate::zotero::client::{
        Client, ClientPolicy, RetryPolicy, Source, no_throttle_no_backoff_policies, remote_policy,
    };
    use crate::zotero::contracts::WriteOutcomeStatus;
    use crate::zotero::contracts::{ItemOperation, WriteOptions};
    use crate::zotero::driver::{
        Authenticated, LocalClient, RemoteClient, SelectedReadService, TransportEnablement, Validated, ZoteroDriver,
    };
    use crate::zotero::generated::zotero_web::types;
    use httpmock::Method::{DELETE, GET, PATCH, POST};
    use tokio::sync::Barrier;

    use super::{SearchParams, ZoteroService};

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    fn config_at(url: &str, api_key: Option<&str>) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: url.to_owned(),
            web_base_url: url.to_owned(),
            api_key: api_key.map(str::to_owned),
            library_id: "0".to_owned(),
            library_type: "users".to_owned(),
        }
    }

    fn item_data(item_type: &str, title: &str) -> types::ItemData {
        types::ItemData {
            item_type: item_type.into(),
            title: Some(title.into()),
            ..Default::default()
        }
    }

    fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
        crate::zotero::test_fixtures::item(key, version, item_type, title)
    }

    fn remote_service_for_test(
        server: &httpmock::MockServer,
        api_key: &str,
    ) -> ZoteroService<RemoteClient<Authenticated>> {
        let client = Client::new(Source::Remote, &server.base_url(), &no_throttle_no_backoff_policies().remote);
        ZoteroService::new(
            RemoteClient::from_shared_client_for_tests(client),
            &config_at(&server.base_url(), Some(api_key)),
            0,
        )
    }

    fn mock_local_health(server: &httpmock::MockServer) {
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

    fn mock_remote_auth(server: &httpmock::MockServer, api_key: &str) {
        server.get_current_key(|when, then| {
            when.zotero_api_key(api_key).zotero_api_version(3);
            let key_info = types::KeyInfo {
                access: None,
                key: Some(api_key.to_owned()),
                user_id: 0,
                username: "test-user".to_owned(),
            };
            then.ok(&key_info);
        });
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

    fn fast_remote_policy_for_tests() -> ClientPolicy {
        let mut policy = remote_policy();
        policy.retry = RetryPolicy {
            total_attempts: NonZeroU32::new(3).expect("3 is non-zero"),
            base_delay: Duration::from_millis(20),
            multiplier: 2,
            cap: Duration::from_millis(80),
        };
        // Shared-client tests exercise concurrency/retry/pause behavior without the
        // default 1 req/s pacing quota.
        policy.general_quota = None;
        policy
    }

    fn one_attempt_remote_policy_for_tests() -> ClientPolicy {
        let mut policy = remote_policy();
        policy.retry = RetryPolicy {
            total_attempts: NonZeroU32::new(1).expect("1 is non-zero"),
            base_delay: Duration::from_millis(20),
            multiplier: 2,
            cap: Duration::from_millis(80),
        };
        policy.general_quota = None;
        policy
    }

    /// Builds two typed service wrappers over ONE shared remote-policy client.
    ///
    /// These tests assert shared gateway state (retry/pause/quota) across callers,
    /// not local-vs-remote transport isolation.
    fn shared_services_over_shared_remote_client_with_policy(
        server: &httpmock::MockServer,
        api_key: &str,
        policy: &ClientPolicy,
    ) -> (ZoteroService<LocalClient<Validated>>, ZoteroService<RemoteClient<Authenticated>>) {
        let shared_client = Client::new(Source::Remote, &server.base_url(), policy);
        let cfg = config_at(&server.base_url(), Some(api_key));
        let local = ZoteroService::new(LocalClient::from_shared_client_for_tests(shared_client.clone()), &cfg, 0);
        let remote = ZoteroService::new(RemoteClient::from_shared_client_for_tests(shared_client), &cfg, 0);
        (local, remote)
    }

    #[tokio::test]
    async fn read_methods_route_through_gateway_and_return_expected_shapes() {
        let server = httpmock::MockServer::start();
        mock_local_health(&server);

        let get_item_response = item("JTEMAB23", 10, "book", "Gateway Item");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JTEMAB23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&get_item_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "10");
        });

        let search_response = vec![item("SRCHAB23", 11, "book", "Search Hit")];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .q("gateway")
                .limit(NonZeroU64::new(10).expect("10 is non-zero"))
                .start(0)
                .zotero_api_version(3);
            then.ok(&search_response.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11");
        });

        let children_response = vec![item("CHLDAB23", 12, "note", "Child")];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JTEMAB23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&children_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12");
        });

        let collection_items_response = vec![item("COLLAB23", 13, "book", "Collection Item")];
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CLKKEY23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection_items_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13");
        });

        let tags_response: Vec<types::Tag> = Vec::new();
        server.list_tags(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
            then.ok(&tags_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "14");
        });

        let fulltext_response = types::FulltextContent {
            content: "Fulltext content".to_owned(),
            indexed_chars: Some(16),
            total_chars: Some(16),
            indexed_pages: None,
            total_pages: None,
        };
        server.get_item_fulltext(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JTEMAB23".parse().expect("valid key"))
                .zotero_api_key("")
                .zotero_api_version(3);
            then.ok(&fulltext_response).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "15");
        });

        let driver = ZoteroDriver::new(
            &config_at(&server.base_url(), None),
            TransportEnablement {
                local: true,
                remote: false,
            },
        )
        .await
        .expect("driver should construct");

        let service = match driver.read_service().expect("local read service should be available") {
            SelectedReadService::Local(service) => service.clone(),
            SelectedReadService::Remote(_) => panic!("expected local read backend"),
        };

        let got_item = service.get_item("JTEMAB23").await.expect("get_item should succeed");
        assert_eq!(got_item.data.key, "JTEMAB23");
        assert_eq!(got_item.library_version, Some(10));

        let search_params = SearchParams {
            query: "gateway",
            qmode: None,
            collection_keys: &[],
            tags_all: &[],
            tags_any: &[],
            item_types: &[],
            include_trashed: false,
            sort_field: None,
            sort_direction: None,
            limit: Some(10),
            cursor: None,
        };
        let search = service.search_items_advanced(&search_params).await.expect("search_items_advanced should succeed");
        assert_eq!(search.data.len(), 1);
        assert_eq!(search.data[0].key, "SRCHAB23");

        let children = service.get_item_children("JTEMAB23").await.expect("get_item_children should succeed");
        assert_eq!(children.data.len(), 1);
        assert_eq!(children.data[0].key, "CHLDAB23");

        let collection_items =
            service.get_collection_items("CLKKEY23").await.expect("get_collection_items should succeed");
        assert_eq!(collection_items.data.len(), 1);
        assert_eq!(collection_items.data[0].key, "COLLAB23");

        let tags = service.list_tags().await.expect("list_tags should succeed");
        assert!(tags.data.is_empty());

        let fulltext = service.get_item_fulltext("JTEMAB23").await.expect("get_item_fulltext should succeed");
        assert_eq!(fulltext.data.content, "Fulltext content");
    }

    #[tokio::test]
    async fn write_methods_and_batch_execution_use_gateway() {
        let api_key = "test-key";
        let server = httpmock::MockServer::start();
        mock_remote_auth(&server, api_key);

        let patch = types::ItemPatch {
            title: Some("Updated via gateway".to_owned()),
            ..Default::default()
        };
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PATCHAB2".parse().expect("valid key"))
                .if_unmodified_since_version(3)
                .zotero_api_key(api_key)
                .zotero_api_version(3)
                .body(&patch);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
        });

        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"DELETAB2".parse().expect("valid key"))
                .if_unmodified_since_version(7)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "8");
        });

        let mut create_resp = types::MultiWriteResponse::default();
        create_resp.success.insert("0".to_owned(), "NOTE0001".to_owned());
        server.create_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key(api_key).zotero_api_version(3);
            then.ok(&create_resp).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
        });

        let driver = ZoteroDriver::new(
            &config_at(&server.base_url(), Some(api_key)),
            TransportEnablement {
                local: false,
                remote: true,
            },
        )
        .await
        .expect("driver should construct");
        let service = driver.write_service().expect("remote write service should be available");

        let patched = service.patch_item("PATCHAB2", 3, patch.clone()).await.expect("patch_item should succeed");
        assert_eq!(patched.item_key, "PATCHAB2");
        assert_eq!(patched.new_version, 4);

        let deleted = service.delete_item("DELETAB2", 7).await.expect("delete_item should succeed");
        assert_eq!(deleted.item_key, "DELETAB2");
        assert_eq!(deleted.new_version, 8);

        let created_note =
            service.create_note("PARENT01", "<p>Gateway note</p>", None).await.expect("create_note should succeed");
        assert_eq!(created_note.item_key, "NOTE0001");
        assert_eq!(created_note.new_version, 9);

        let outcomes = service
            .execute_item_operations(
                &[ItemOperation::CreateNote {
                    parent_item_key: "PARENT02".to_owned(),
                    note_html: "<p>Batch note</p>".to_owned(),
                }],
                &WriteOptions::default(),
            )
            .await;
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].status, WriteOutcomeStatus::Success);
        assert_eq!(outcomes[0].op, "create_note");
        assert_eq!(outcomes[0].target_key.as_deref(), Some("NOTE0001"));
    }

    #[tokio::test]
    async fn update_relations_preserves_single_targets_and_rejects_multi_target_current_values() {
        let api_key = "relation-test-key";
        let server = httpmock::MockServer::start();
        let mut single = item("RELATE23", 3, "journalArticle", "Relation test");
        single.data.relations = Some(types::ReadRelations::from(std::collections::HashMap::from([(
            "existing".to_owned(),
            types::ReadRelationValue::String("https://example.test/old".to_owned()),
        )])));
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"RELATE23".parse().expect("valid item key"))
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.ok(&single).into_inner();
        });
        let expected = types::ItemPatch {
            relations: Some(types::Relations::from(std::collections::HashMap::from([
                ("existing".to_owned(), "https://example.test/old".to_owned()),
                ("added".to_owned(), "https://example.test/new".to_owned()),
            ]))),
            ..Default::default()
        };
        let single_patch = server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"RELATE23".parse().expect("valid item key"))
                .if_unmodified_since_version(3)
                .zotero_api_key(api_key)
                .zotero_api_version(3)
                .body(&expected);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
        });

        let service = remote_service_for_test(&server, api_key);
        let addition = crate::zotero::contracts::Relation {
            predicate: "added".to_owned(),
            target: "https://example.test/new".to_owned(),
        };
        let result = service
            .update_relations("RELATE23", 3, Some(std::slice::from_ref(&addition)), None)
            .await
            .expect("single-target current relations remain writable");
        assert_eq!(result.new_version, 4);
        single_patch.assert();

        let mut multiple = item("RELATE24", 5, "journalArticle", "Multi relation");
        multiple.data.relations = Some(types::ReadRelations::from(std::collections::HashMap::from([(
            "existing".to_owned(),
            types::ReadRelationValue::Array(vec!["https://example.test/one".into(), "https://example.test/two".into()]),
        )])));
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"RELATE24".parse().expect("valid item key"))
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.ok(&multiple).into_inner();
        });
        let multi_patch = server.mock(|when, then| {
            when.method(PATCH).path("/users/0/items/RELATE24");
            then.status(204);
        });
        let error = service
            .update_relations("RELATE24", 5, Some(std::slice::from_ref(&addition)), None)
            .await
            .expect_err("multi-target current values must not be truncated into a write");
        assert!(
            matches!(error, crate::zotero::contracts::WriteError::Config(message) if message.contains("multi-target") && message.contains("existing"))
        );
        assert_eq!(multi_patch.calls(), 0, "unsupported current values fail before PATCH");
    }

    #[tokio::test]
    async fn shared_single_client_throttles_many_distinct_service_callers_concurrently() {
        let api_key = "test-key";
        let server = httpmock::MockServer::start();
        let delay = Duration::from_millis(90);

        let item_a = item("ABCD2345", 10, "book", "Shared A");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ABCD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&item_a).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "10").delay(delay);
        });

        let item_b = item("EFGH2345", 11, "book", "Shared B");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"EFGH2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&item_b).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "11").delay(delay);
        });

        let search_a = vec![item("SRCHA001", 12, "book", "Search A")];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("shared-a").zotero_api_version(3);
            then.ok(&search_a.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12").delay(delay);
        });

        let search_b = vec![item("SRCHB001", 13, "book", "Search B")];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("shared-b").zotero_api_version(3);
            then.ok(&search_b.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "13").delay(delay);
        });

        let children_a = vec![item("CHLDA001", 14, "note", "Child A")];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JKLM2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&children_a).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "14").delay(delay);
        });

        let children_b = vec![item("CHLDB001", 15, "note", "Child B")];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"NPQR2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&children_b).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "15").delay(delay);
        });

        let collection_items = vec![item("COLLA001", 16, "book", "Collection item")];
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"STUV2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection_items).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "16").delay(delay);
        });

        let tags: Vec<types::Tag> = Vec::new();
        server.list_tags(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
            then.ok(&tags).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "17").delay(delay);
        });

        let fulltext = types::FulltextContent {
            content: "shared fulltext".to_owned(),
            indexed_chars: Some(14),
            total_chars: Some(14),
            indexed_pages: None,
            total_pages: None,
        };
        server.get_item_fulltext(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"WXYZ2345".parse().expect("valid key"))
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.ok(&fulltext).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "18").delay(delay);
        });

        let patch = types::ItemPatch {
            title: Some("Updated in shared test".to_owned()),
            ..Default::default()
        };
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ABCD6789".parse().expect("valid key"))
                .if_unmodified_since_version(1)
                .zotero_api_key(api_key)
                .zotero_api_version(3)
                .body(&patch);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "19").delay(delay);
        });

        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"EFGH6789".parse().expect("valid key"))
                .if_unmodified_since_version(1)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "20").delay(delay);
        });

        let mut create_resp = types::MultiWriteResponse::default();
        create_resp.success.insert("0".to_owned(), "NEW00001".to_owned());
        server.create_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .if_unmodified_since_version(1)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.ok(&create_resp).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "21").delay(delay);
        });

        let (local, remote) =
            shared_services_over_shared_remote_client_with_policy(&server, api_key, &fast_remote_policy_for_tests());
        let barrier = Arc::new(Barrier::new(12));
        let started = Instant::now();
        let mut joins = Vec::new();

        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.get_item("ABCD2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.search_items("shared-a").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.get_item_children("JKLM2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.get_collection_items("STUV2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.list_tags().await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let local = local.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                local.get_item_fulltext("WXYZ2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote.get_item("EFGH2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote.search_items("shared-b").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote.get_item_children("NPQR2345").await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            let patch = patch.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote.patch_item("ABCD6789", 1, patch).await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote.delete_item("EFGH6789", 1).await.map(|_| ()).map_err(|e| e.to_string())
            }));
        }
        {
            let barrier = Arc::clone(&barrier);
            let remote = remote.clone();
            joins.push(tokio::spawn(async move {
                barrier.wait().await;
                remote
                    .create_item(item_data("book", "Created via shared client"), Some(1))
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }));
        }

        for join in joins {
            join.await.expect("task should join").expect("shared-client caller should succeed");
        }

        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(220),
            "shared remote policy gate should throttle 12 delayed callers through <=4 in-flight batches; elapsed={elapsed:?}"
        );
    }

    #[tokio::test]
    async fn shared_single_client_retries_retryable_service_methods_but_not_post() {
        let api_key = "test-key";
        let server = httpmock::MockServer::start();

        let get_item_retry = server.mock(|when, then| {
            when.method(GET).path("/users/0/items/STUV6789");
            then.status(500);
        });
        let patch_retry = server.mock(|when, then| {
            when.method(PATCH)
                .path("/users/0/items/WXYZ6789")
                .header("if-unmodified-since-version", "1")
                .header("zotero-api-key", api_key);
            then.status(500);
        });
        let delete_retry = server.mock(|when, then| {
            when.method(DELETE)
                .path("/users/0/items/QRST6789")
                .header("if-unmodified-since-version", "1")
                .header("zotero-api-key", api_key);
            then.status(500);
        });
        let create_post = server.mock(|when, then| {
            when.method(POST)
                .path("/users/0/items")
                .header("if-unmodified-since-version", "1")
                .header("zotero-api-key", api_key);
            then.status(500);
        });

        let (local, remote) =
            shared_services_over_shared_remote_client_with_policy(&server, api_key, &fast_remote_policy_for_tests());

        assert!(local.get_item("STUV6789").await.is_err());
        let patch = types::ItemPatch {
            title: Some("retry patch".to_owned()),
            ..Default::default()
        };
        assert!(remote.patch_item("WXYZ6789", 1, patch).await.is_err());
        assert!(remote.delete_item("QRST6789", 1).await.is_err());
        assert!(remote.create_item(item_data("book", "retry create"), Some(1)).await.is_err());

        assert_eq!(get_item_retry.calls_async().await, 3);
        assert_eq!(patch_retry.calls_async().await, 3);
        assert_eq!(delete_retry.calls_async().await, 3);
        assert_eq!(create_post.calls_async().await, 1);
    }

    #[tokio::test]
    async fn shared_single_client_retry_after_pause_blocks_follow_up_other_caller() {
        let api_key = "test-key";
        let server = httpmock::MockServer::start();

        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("rate-limited").zotero_api_version(3);
            then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
        });

        let patch = types::ItemPatch {
            title: Some("after retry-after".to_owned()),
            ..Default::default()
        };
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JKLM6789".parse().expect("valid key"))
                .if_unmodified_since_version(1)
                .zotero_api_key(api_key)
                .zotero_api_version(3)
                .body(&patch);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "22");
        });

        let (local, remote) = shared_services_over_shared_remote_client_with_policy(
            &server,
            api_key,
            &one_attempt_remote_policy_for_tests(),
        );
        let _ = local.search_items("rate-limited").await;

        let start = Instant::now();
        remote.patch_item("JKLM6789", 1, patch).await.expect("follow-up caller should succeed after pause");
        assert!(start.elapsed() >= Duration::from_millis(700));
    }

    #[tokio::test]
    async fn shared_single_client_backoff_pause_blocks_follow_up_other_caller() {
        let api_key = "test-key";
        let server = httpmock::MockServer::start();

        let first = item("NPQR6789", 30, "book", "Backoff trigger");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"NPQR6789".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&first).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "30").header("Backoff", "1");
        });

        let tags: Vec<types::Tag> = Vec::new();
        server.list_tags(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_version(3);
            then.ok(&tags).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "31");
        });

        let (local, remote) = shared_services_over_shared_remote_client_with_policy(
            &server,
            api_key,
            &one_attempt_remote_policy_for_tests(),
        );
        remote.get_item("NPQR6789").await.expect("backoff trigger caller should succeed");

        let start = Instant::now();
        local.list_tags().await.expect("follow-up caller should succeed after backoff pause");
        assert!(start.elapsed() >= Duration::from_millis(700));
    }
}
