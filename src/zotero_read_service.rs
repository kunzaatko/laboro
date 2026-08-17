//! Shared Zotero read service — routes reads through the local API.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero reads go through the **LOCAL API only** (primary path) — see
//! `ARCHITECTURE.md` invariant #3 and the [`integrations`][super::integrations]
//! module docs for the full routing boundary. Writes go through the web API
//! via [`ZoteroWriteService`][super::zotero_write_service], never here.
//!
//! ## Role in the Layering
//!
//! This service is the **shared internal layer** reused by both MCP handlers
//! and the indexing pipeline. MCP handlers are thin adapters over this service
//! — they do not call the local API directly. The `index` subcommand reuses
//! this same service without going through MCP (invariant #2).
//!
//! ## Generated Client Reuse
//!
//! The read service uses the progenitor-generated [`zotero_web::Client`],
//! instantiated with the **local** base URL (`http://localhost:23119/api/`).
//! The local and web APIs share identical JSON shapes for read responses, so
//! the same generated client methods work against both — the routing boundary
//! is enforced by the base URL, not by a separate client type.
//!
//! ## Version Context
//!
//! Every read method returns a [`VersionedResponse<T>`] carrying the
//! `Last-Modified-Version` header from the Zotero API. Downstream write/sync
//! flows forward this version as `If-Unmodified-Since-Version` for optimistic
//! concurrency (see the [`ZoteroWriteService`][super::zotero_write_service]).
//!
//! ## Cursor Pagination
//!
//! List endpoints (`search_items_advanced`, `list_collections_paged`,
//! `list_tags_paged`) return a [`VersionedResponse`] whose `total_results`
//! field carries the `Total-Results` header. Callers use this to determine
//! whether a next-page cursor should be returned. Cursors are opaque
//! base64-encoded offsets — the caller passes them back unchanged to resume.
//!
//! ## Native vs Semantic Search
//!
//! [`ZoteroReadService::search_items`] performs Zotero-native metadata search
//! (the `q` query parameter). This is distinct from semantic retrieval (Qdrant)
//! — see `ARCHITECTURE.md` invariant #8. The two search paths must not be
//! merged.

use crate::integrations::ZoteroApiError;
use crate::integrations::ZoteroConfig;
use crate::integrations::extract_total_results;
use crate::integrations::extract_version;
use crate::integrations::parse_library_type;
use crate::integrations::zotero_web::types;
use crate::mcp_server::AttachmentSelectionMode;
use crate::mcp_server::FulltextMode;
use crate::mcp_server::ItemBundle;
use crate::zotero_client::{Client as ZoteroClient, RequestClass, Source, local_policy};
use base64::Engine as _;
use progenitor_client::{Error as ProgenitorError, ResponseValue};
use std::num::NonZeroU64;

/// Default page size when the caller does not specify a limit.
const DEFAULT_PAGE_SIZE: usize = 50;

/// Maximum page size allowed by the Zotero API.
const MAX_PAGE_SIZE: usize = 100;

/// A read response carrying the Zotero library version context.
///
/// The Zotero API returns `Last-Modified-Version` on every read response. This
/// wrapper preserves that version so downstream write/sync flows can forward it
/// as `If-Unmodified-Since-Version` (optimistic concurrency) without an extra
/// GET to discover the current version.
///
/// `library_version` is `Option` because the header may be absent on some
/// responses (e.g. error fallbacks); callers decide how to handle `None`.
///
/// `total_results` carries the `Total-Results` header from list endpoints,
/// used to determine whether a next-page cursor should be returned.
#[derive(Debug, Clone)]
pub struct VersionedResponse<T> {
    /// The decoded response payload.
    pub data: T,
    /// The `Last-Modified-Version` header value, when present.
    pub library_version: Option<i64>,
    /// The `Total-Results` header value, when present (list endpoints only).
    pub total_results: Option<u64>,
}

/// Errors from Zotero read operations.
///
/// Thin wrapper around [`ZoteroApiError`] so the read service exposes its own
/// error type (decoupling callers from the integration layer) without
/// duplicating the variant structure. The integration layer already provides
/// matchable `Http` / `Api` / `Config` variants; callers reach them via
/// [`ReadError::inner`].
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the service layer exposes matchable
/// error variants so callers (MCP handlers, index pipeline) can distinguish
/// transport failures from Zotero-level API errors and configuration issues.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct ReadError(#[from] ZoteroApiError);

impl ReadError {
    /// Returns the underlying integration-layer error.
    ///
    /// Callers match on this to distinguish `Http` / `Api` / `Config` cases.
    pub fn inner(&self) -> &ZoteroApiError {
        &self.0
    }
}

/// Parameters for an advanced item search.
///
/// Decouples the service from MCP-layer types. The MCP handler maps from its
/// own `SearchItemsParams` to this struct at the adapter boundary.
pub(crate) struct SearchParams<'a> {
    pub query: &'a str,
    pub qmode: Option<&'a str>,
    pub collection_keys: &'a [String],
    pub tags_all: &'a [String],
    pub tags_any: &'a [String],
    pub item_types: &'a [String],
    pub include_trashed: bool,
    pub sort_field: Option<&'a str>,
    pub sort_direction: Option<&'a str>,
    pub limit: Option<usize>,
    pub cursor: Option<&'a str>,
}

/// Parameters for a paginated collection listing.
#[allow(dead_code)]
pub(crate) struct CollectionListParams<'a> {
    pub root_collection_key: Option<&'a str>,
    pub include_trashed: bool,
    pub limit: Option<usize>,
    pub cursor: Option<&'a str>,
}

/// Parameters for a paginated tag listing.
#[allow(dead_code)]
pub(crate) struct TagListParams<'a> {
    pub prefix: Option<&'a str>,
    pub collection_key: Option<&'a str>,
    pub item_type: Option<&'a str>,
    pub limit: Option<usize>,
    pub cursor: Option<&'a str>,
}

#[derive(Clone)]
pub struct ZoteroReadService {
    /// Shared gateway client targeting the local API base URL.
    client: ZoteroClient,
    /// Active library type (`"users"` or `"groups"`) from configuration.
    library_type: String,
    /// Active library ID parsed from configuration.
    library_id: i64,
    /// API key from configuration, if present. The local API does not require
    /// a key, but some endpoints (e.g. `get_item_fulltext`) have generated
    /// builders that require one — we pass an empty string when absent.
    api_key: Option<String>,
}

impl std::fmt::Debug for ZoteroReadService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZoteroReadService")
            .field("library_type", &self.library_type)
            .field("library_id", &self.library_id)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

impl ZoteroReadService {
    /// Creates a new read service from a [`ZoteroConfig`].
    ///
    /// Builds a [`zotero_web::Client`] targeting the configured local API base
    /// URL. The local API requires no API key, so this succeeds even without
    /// one configured.
    ///
    /// The active library identity (`library_type`, `library_id`) is sourced
    /// from the config and stored in the service — read methods no longer
    /// accept per-call library parameters.
    pub fn new(config: &ZoteroConfig) -> Result<Self, ReadError> {
        let client = ZoteroClient::new(Source::Local, &config.local_base_url, &local_policy());
        let library_id = parse_library_id(&config.library_id).map_err(ReadError::from)?;
        Ok(Self {
            client,
            library_type: config.library_type.clone(),
            library_id,
            api_key: config.api_key().map(|s| s.to_owned()),
        })
    }

    /// Creates a read service from an existing [`zotero_web::Client`] and
    /// explicit library identity.
    ///
    /// Used by tests and by callers that already hold a configured client.
    /// The client should be constructed with the local base URL to respect
    /// the routing boundary.
    #[allow(dead_code)]
    pub fn with_client(client: crate::integrations::zotero_web::Client, library_type: &str, library_id: i64) -> Self {
        let client = ZoteroClient::new(Source::Local, &client.baseurl, &local_policy());
        Self {
            client,
            library_type: library_type.to_owned(),
            library_id,
            api_key: None,
        }
    }

    /// Returns the API key for endpoints that require one, or an empty string.
    /// The local API ignores the key header.
    fn api_key_or_empty(&self) -> &str {
        self.api_key.as_deref().unwrap_or("")
    }

    /// Retrieves a single item by key from the local API.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn get_item(&self, item_key: &str) -> Result<VersionedResponse<types::Item>, ReadError> {
        let lt = parse_library_type::<types::GetItemLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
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
    ) -> Result<(Vec<types::Item>, Vec<crate::mcp_server::PartialFailure>, Option<i64>), ReadError> {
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
                        e.inner(),
                        ZoteroApiError::Api {
                            status: 404,
                            ..
                        }
                    );
                    failures.push(crate::mcp_server::PartialFailure {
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
    ) -> Result<(Vec<ItemBundle>, Vec<crate::mcp_server::PartialFailure>, Vec<String>, Option<i64>), ReadError> {
        let (items, failures, library_version) = self.get_items(item_keys).await?;

        let mut bundles: Vec<ItemBundle> = Vec::with_capacity(items.len());
        let mut warnings = Vec::new();

        for item in items {
            let item_key = item.key.clone();

            let notes = if include_notes {
                match self.get_item_children_filtered(&item_key, Some("note")).await {
                    Ok(resp) => Some(resp.data),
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
                    Ok(resp) => Some(resp.data),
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
                            Some(ft)
                        } else {
                            Some(resp.data)
                        }
                    }
                    Err(e) => {
                        warnings.push(format!("Failed to fetch fulltext for {item_key}: {e}"));
                        None
                    }
                },
            };

            bundles.push(ItemBundle {
                item,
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
        let lt = parse_library_type::<types::ListItemChildrenLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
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
        let lt = parse_library_type::<types::ListItemChildrenLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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
        Ok(versioned(rv))
    }

    /// Performs a Zotero-native metadata search for items.
    ///
    /// This is the local-API `q` search, distinct from semantic retrieval
    /// (Qdrant) — see `ARCHITECTURE.md` invariant #8.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn search_items(&self, query: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt =
            parse_library_type::<types::ListItemsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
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
            let lt = parse_library_type::<types::ListCollectionItemsLibraryType>(&self.library_type)
                .map_err(ZoteroApiError::Config)?;
            let ck_enum: types::ListCollectionItemsCollectionKey =
                ck.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {ck}")))?;

            let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
            let qmode = params.qmode;
            let sort_field = params.sort_field;
            let sort_direction = params.sort_direction;
            let query = params.query;
            let sdk = self.client.sdk().clone();
            let rv = self
                .client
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
            return Ok(versioned(rv));
        }

        // Default: use the /items endpoint (no collection filter).
        let lt =
            parse_library_type::<types::ListItemsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
        let qmode = params.qmode;
        let sort_field = params.sort_field;
        let sort_direction = params.sort_direction;
        let include_trashed = params.include_trashed;
        let query = params.query;
        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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
        Ok(versioned(rv))
    }

    /// Lists all collections in the library.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn list_collections(&self) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let lt = parse_library_type::<types::ListCollectionsLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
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

        let lt = parse_library_type::<types::ListCollectionsLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);

        // root_collection_key is not a direct query parameter on /collections.
        // The Zotero API uses /collections/<key>/collections for sub-collections.
        // For v1, we list all collections and let the caller filter client-side.
        // (The MCP handler adds a warning if root_collection_key is set.)

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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
        Ok(versioned(rv))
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
        let lt = parse_library_type::<types::ListCollectionItemsLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;
        let ck: types::ListCollectionItemsCollectionKey = collection_key
            .try_into()
            .map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {collection_key}")))?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
    }

    /// Lists all tags in the library.
    ///
    /// Uses the active library identity stored in the service.
    #[allow(dead_code)]
    pub async fn list_tags(&self) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let lt =
            parse_library_type::<types::ListTagsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let sdk = self.client.sdk().clone();
        let rv = self
            .client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                async move {
                    sdk.list_tags().library_type(lt).library_id(self.library_id).zotero_api_version(3).send().await
                }
            })
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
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
            let lt = parse_library_type::<types::ListCollectionTagsLibraryType>(&self.library_type)
                .map_err(ZoteroApiError::Config)?;
            let ck_enum: types::ListCollectionTagsCollectionKey =
                ck.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {ck}")))?;

            let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);

            // Note: ListCollectionTags does not support q/prefix filtering.
            // Prefix filtering is applied client-side by the caller if needed.

            let sdk = self.client.sdk().clone();
            let rv = self
                .client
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
            return Ok(versioned(rv));
        }

        // Default: use the /tags endpoint.
        let lt =
            parse_library_type::<types::ListTagsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let page_limit = NonZeroU64::new(limit as u64).unwrap_or(NonZeroU64::MIN);
        let prefix = params.prefix;
        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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
        Ok(versioned(rv))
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
        let lt = parse_library_type::<types::GetItemFulltextLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;
        let ik: types::GetItemFulltextItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let api_key = self.api_key_or_empty().to_owned();
        let sdk = self.client.sdk().clone();
        let rv = self
            .client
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

        Ok(versioned(rv))
    }
}

// --- Cursor helpers (sync domain logic) ---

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
fn build_tag_query(tags_all: &[String], tags_any: &[String]) -> String {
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
fn build_item_type_query(item_types: &[String]) -> String {
    item_types.join(" || ")
}

// --- Helpers ---

/// Converts a progenitor [`ResponseValue<T>`] into a [`VersionedResponse<T>`],
/// extracting the `Last-Modified-Version` and `Total-Results` headers.
fn versioned<T>(rv: ResponseValue<T>) -> VersionedResponse<T> {
    let library_version = extract_version(rv.headers());
    let total_results = extract_total_results(rv.headers());
    let data = rv.into_inner();
    VersionedResponse {
        data,
        library_version,
        total_results,
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::LAST_MODIFIED_VERSION_HEADER;
    use crate::integrations::TOTAL_RESULTS_HEADER;

    #[test]
    fn extract_version_from_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("42"));
        assert_eq!(extract_version(&headers), Some(42));
    }

    #[test]
    fn extract_version_missing_header() {
        let headers = reqwest::header::HeaderMap::new();
        assert_eq!(extract_version(&headers), None);
    }

    #[test]
    fn extract_version_unparseable() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(LAST_MODIFIED_VERSION_HEADER, reqwest::header::HeaderValue::from_static("not-a-number"));
        assert_eq!(extract_version(&headers), None);
    }

    #[test]
    fn extract_total_results_from_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(TOTAL_RESULTS_HEADER, reqwest::header::HeaderValue::from_static("123"));
        assert_eq!(extract_total_results(&headers), Some(123));
    }

    #[test]
    fn extract_total_results_missing() {
        let headers = reqwest::header::HeaderMap::new();
        assert_eq!(extract_total_results(&headers), None);
    }

    #[test]
    fn parse_library_id_valid() {
        assert_eq!(parse_library_id("0").unwrap(), 0);
        assert_eq!(parse_library_id("12345").unwrap(), 12345);
    }

    #[test]
    fn parse_library_id_invalid() {
        assert!(parse_library_id("abc").is_err());
        assert!(parse_library_id("").is_err());
    }

    #[test]
    fn map_progenitor_error_invalid_request_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::InvalidRequest("bad request".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, ZoteroApiError::Config(ref msg) if msg.contains("bad request")));
    }

    #[test]
    fn map_progenitor_error_custom_maps_to_config() {
        let e: ProgenitorError<()> = ProgenitorError::Custom("custom error".into());
        let mapped = map_progenitor_error(e);
        assert!(matches!(mapped, ZoteroApiError::Config(ref msg) if msg.contains("custom error")));
    }

    #[test]
    fn cursor_roundtrip() {
        for offset in [0u64, 1, 50, 100, 9999] {
            let cursor = encode_cursor(offset);
            let decoded = decode_cursor(Some(&cursor)).unwrap();
            assert_eq!(decoded, offset);
        }
    }

    #[test]
    fn cursor_none_returns_zero() {
        assert_eq!(decode_cursor(None).unwrap(), 0);
    }

    #[test]
    fn cursor_invalid_base64() {
        assert!(decode_cursor(Some("!!!not-base64!!!")).is_err());
    }

    #[test]
    fn cursor_invalid_utf8() {
        // Valid base64 but not valid UTF-8 when decoded
        let bad = base64::engine::general_purpose::STANDARD.encode([0xFF, 0xFE]);
        assert!(decode_cursor(Some(&bad)).is_err());
    }

    #[test]
    fn cursor_not_a_number() {
        let cursor = base64::engine::general_purpose::STANDARD.encode("not-a-number");
        assert!(decode_cursor(Some(&cursor)).is_err());
    }

    #[test]
    fn build_tag_query_empty() {
        assert_eq!(build_tag_query(&[], &[]), "");
    }

    #[test]
    fn build_tag_query_all_only() {
        let tags = vec!["foo".to_string(), "bar".to_string()];
        assert_eq!(build_tag_query(&tags, &[]), "foo & bar");
    }

    #[test]
    fn build_tag_query_any_only() {
        let tags = vec!["baz".to_string(), "qux".to_string()];
        assert_eq!(build_tag_query(&[], &tags), "baz || qux");
    }

    #[test]
    fn build_tag_query_both() {
        let all = vec!["foo".to_string()];
        let any = vec!["bar".to_string(), "baz".to_string()];
        assert_eq!(build_tag_query(&all, &any), "foo & bar || baz");
    }

    #[test]
    fn build_item_type_query_empty() {
        assert_eq!(build_item_type_query(&[]), "");
    }

    #[test]
    fn build_item_type_query_multiple() {
        let types = vec!["book".to_string(), "journalArticle".to_string()];
        assert_eq!(build_item_type_query(&types), "book || journalArticle");
    }
}
