//! Shared Zotero interaction driver and verified transport clients.
//!
//! This module owns the `ZoteroDriver` (sole owner of Zotero interaction
//! configuration, verified typed clients, and read/write service selection),
//! the parametric typed client wrappers (`LocalClient<Validated>` and
//! `RemoteClient<Authenticated>`) that encode verified transport state in
//! their types, and the transport-capability marker traits that bound service
//! method surfaces (see the `zotero-library-driver` OpenSpec spec).
//!
//! Only the verified client states are retained as accessible clients and used
//! to construct read- or write-capable services. A disabled transport is never
//! constructed, health-checked, selected, or used as a fallback path.

use std::fmt;
use std::future::Future;
use std::marker::PhantomData;

use crate::integrations::{ZoteroConfig, extract_version};
use crate::zotero::client::{Client, ClientPolicies, RequestClass, Source};
use crate::zotero::contracts::{AttachmentSelectionMode, FulltextMode, ItemBundle};
use crate::zotero::contracts::{CollectionListParams, SearchParams, TagListParams};
use crate::zotero::contracts::{ReadError, VersionedResponse, WriteError, WriteOutcome, WriteResult};
use crate::zotero::generated::zotero_web;
use crate::zotero::service::ZoteroService;

/// Marker for a validated local client (passed the local health check).
#[derive(Debug, Clone)]
pub struct Validated;

/// Marker for an authenticated remote client (API key validated + library
/// access verified).
#[derive(Debug, Clone)]
pub struct Authenticated;

/// Read-capable transport. Implemented for validated local and authenticated
/// remote clients.
pub trait ReadCapable: TransportClient {}
/// Write-capable transport. Implemented for authenticated remote clients only.
pub trait WriteCapable: TransportClient {}

/// A typed transport client exposing the shared execution-gateway `Client`.
pub trait TransportClient {
    /// Returns the shared execution-gateway client.
    fn inner(&self) -> &Client;
    /// The transport source (local or remote).
    fn source(&self) -> Source {
        self.inner().source
    }
}

/// Typed local transport wrapper. Only `Validated` states are usable.
#[derive(Clone)]
pub struct LocalClient<State = Validated> {
    inner: Client,
    _state: PhantomData<State>,
}

/// An un-validated local client (constructed but not yet health-checked).
#[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
pub type LocalClientUnvalidated = LocalClient<()>;

impl LocalClient<()> {
    /// Runs the local library-version health check and, on success, returns a
    /// validated [`LocalClient`].
    ///
    /// The check succeeds only when `GET /{library_type}/{library_id}/items/top
    /// ?limit=1&format=json` against the local API returns HTTP 200 with a
    /// parseable `Last-Modified-Version` header.
    ///
    /// `format=json` (the Zotero default) is required, not incidental: the
    /// generated SDK types this request as `Vec<Item>`, so a `versions` body
    /// (a key→version map) would fail to deserialize and break the check. The
    /// header is the only signal used here.
    pub async fn validate(self, library_type: &str, library_id: i64) -> Result<LocalClient<Validated>, ReadError> {
        let lt = crate::integrations::parse_library_type::<zotero_web::types::LibraryType>(library_type)
            .map_err(crate::integrations::ZoteroApiError::Config)?;
        let limit = std::num::NonZeroU64::new(1)
            .ok_or_else(|| crate::integrations::ZoteroApiError::Config("invalid health-check limit".into()))?;
        let inner = self.inner.clone();
        let sdk = inner.sdk().clone();
        let rv = inner
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.list_top_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .limit(limit)
                        .format(zotero_web::types::OutputFormat::Json)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero::contracts::map_progenitor_error)?;
        if extract_version(rv.headers()).is_none() {
            return Err(crate::integrations::ZoteroApiError::Config(
                "local health check: missing or unparseable Last-Modified-Version header".into(),
            )
            .into());
        }
        Ok(LocalClient {
            inner,
            _state: PhantomData,
        })
    }
}

impl TransportClient for LocalClient<Validated> {
    fn inner(&self) -> &Client {
        &self.inner
    }
}

impl TransportClient for LocalClient<()> {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
impl ReadCapable for LocalClient<Validated> {}

#[cfg(test)]
impl LocalClient<Validated> {
    /// Constructs a validated local typed client around an already-built shared
    /// gateway client for test-only cross-service wiring.
    pub(crate) fn from_shared_client_for_tests(inner: Client) -> Self {
        Self {
            inner,
            _state: PhantomData,
        }
    }
}

/// Typed remote transport wrapper. Only `Authenticated` states are usable.
#[derive(Clone)]
pub struct RemoteClient<State = Authenticated> {
    inner: Client,
    _state: PhantomData<State>,
}

/// An un-authenticated remote client (constructed but not yet verified).
#[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
pub type RemoteClientUnauthenticated = RemoteClient<()>;

impl RemoteClient<()> {
    /// Validates the API key and configured-library access and, on success,
    /// returns an authenticated [`RemoteClient`].
    ///
    /// Requires both `GET /keys/current` to return HTTP 200 (proving key
    /// validity) and the configured-library versions request to return HTTP
    /// 200 with a parseable `Last-Modified-Version` header (proving library
    /// access). A remote transport without an API key fails authentication.
    pub async fn authenticate(
        self,
        api_key: &str,
        library_type: &str,
        library_id: i64,
    ) -> Result<RemoteClient<Authenticated>, ReadError> {
        // 1) Prove the key is valid via /keys/current.
        let inner = self.inner.clone();
        let sdk = inner.sdk().clone();
        inner
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.to_owned();
                async move { sdk.get_current_key().zotero_api_key(api_key).zotero_api_version(3).send().await }
            })
            .await
            .map_err(crate::zotero::contracts::map_progenitor_error)?;

        // 2) Prove access to the configured library via its versions request.
        //    `format=json` rather than `versions`: the SDK types this as
        //    `Vec<Item>`, so a `versions` body (key→version map) would fail to
        //    deserialize and spuriously fail the check.
        let lt = crate::integrations::parse_library_type::<zotero_web::types::LibraryType>(library_type)
            .map_err(crate::integrations::ZoteroApiError::Config)?;
        let limit = std::num::NonZeroU64::new(1)
            .ok_or_else(|| crate::integrations::ZoteroApiError::Config("invalid health-check limit".into()))?;
        let inner = self.inner.clone();
        let sdk = inner.sdk().clone();
        let rv = inner
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.to_owned();
                async move {
                    sdk.list_top_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .limit(limit)
                        .format(zotero_web::types::OutputFormat::Json)
                        .zotero_api_version(3)
                        .zotero_api_key(api_key)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero::contracts::map_progenitor_error)?;
        if extract_version(rv.headers()).is_none() {
            return Err(crate::integrations::ZoteroApiError::Config(
                "remote verification: missing or unparseable Last-Modified-Version header".into(),
            )
            .into());
        }
        Ok(RemoteClient {
            inner,
            _state: PhantomData,
        })
    }
}

impl TransportClient for RemoteClient<Authenticated> {
    fn inner(&self) -> &Client {
        &self.inner
    }
}

impl TransportClient for RemoteClient<()> {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
// Authenticated remote clients support both reads (remote read fallback) and
// writes; the driver retains them for both service surfaces.
impl ReadCapable for RemoteClient<Authenticated> {}
impl WriteCapable for RemoteClient<Authenticated> {}

#[cfg(test)]
impl RemoteClient<Authenticated> {
    /// Constructs an authenticated remote typed client around an already-built
    /// shared gateway client for test-only cross-service wiring.
    pub(crate) fn from_shared_client_for_tests(inner: Client) -> Self {
        Self {
            inner,
            _state: PhantomData,
        }
    }
}

/// Whether a transport is enabled. Both local and remote are independently
/// configurable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportEnablement {
    pub local: bool,
    pub remote: bool,
}

impl TransportEnablement {
    /// Enables both transports.
    pub fn all() -> Self {
        Self {
            local: true,
            remote: true,
        }
    }
}

/// Constructs a [`Client`] for the given transport with the supplied
/// per-transport policy (rather than hard-coded defaults), so policy can be
/// injected from a future application configuration system while retaining
/// per-transport defaults via [`ClientPolicies::default`].
///
/// This is deliberately a driver-level free function, not a [`Client`] method:
/// [`Client`] is a single-transport execution gateway that must not know about
/// the both-transport [`ClientPolicies`] container or local/remote policy
/// selection (see the `zotero-library-driver` spec — the gateway never selects
/// another backend). Policy selection across local and remote is a transport
/// routing concern owned by the driver, which delegates the actual construction
/// to [`Client::new`].
pub fn build_client(source: Source, base_url: &str, policies: &ClientPolicies) -> Client {
    let policy = match source {
        Source::Local => &policies.local,
        Source::Remote => &policies.remote,
    };
    Client::new(source, base_url, policy)
}

/// Errors from `ZoteroDriver` construction and service selection.
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the driver is a shared internal
/// service whose callers (MCP handlers, tool modules) match specific variants
/// to map to tool surfaces.
#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    /// No usable read backend exists: neither a validated enabled local client
    /// nor an authenticated enabled remote client is available.
    #[error("no usable Zotero read backend is configured or available")]
    NoReadBackend,
    /// No usable write backend exists: no authenticated enabled remote client.
    #[error("no usable Zotero write backend is configured or available")]
    NoWriteBackend,
    /// The active configuration is invalid (e.g. an unparseable library ID).
    #[error("invalid Zotero configuration: {0}")]
    Config(String),
    /// A read/received service error propagated from the underlying layer.
    #[error("Zotero interaction error: {0}")]
    Read(#[from] ReadError),
}

/// Active Zotero library identity for tool-result `context`.
///
/// Canonical library identity shared by the driver and the MCP result
/// envelopes; serialized with the `type`/`id` wire shape required by the
/// `context` contract.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub struct LibraryIdentity {
    /// Library type: `"users"` or `"groups"`.
    #[serde(rename = "type")]
    pub library_type: String,
    /// Library ID (numeric user ID or group ID).
    pub id: String,
}

/// A selected read-backed service, retaining which transport it uses.
///
/// `read_service()` returns one of these rather than a bare
/// `ZoteroService<_>` because Rust cannot directly return either
/// `ZoteroService<LocalClient<Validated>>` or `ZoteroService<RemoteClient<...>>`
/// from a single method without an enum facade.
pub enum SelectedReadService<'a> {
    /// A local-API-backed read service.
    Local(&'a ZoteroService<LocalClient<Validated>>),
    /// A web-API-backed read service (fallback).
    Remote(&'a ZoteroService<RemoteClient<Authenticated>>),
}

impl<'a> SelectedReadService<'a> {
    /// The `context.source` label for the selected backend.
    pub const fn source_label(&self) -> &'static str {
        match self {
            SelectedReadService::Local(_) => "local-api",
            SelectedReadService::Remote(_) => "web-api",
        }
    }

    /// Delegates a read to the selected backend, so callers do not have to
    /// match the enum for every operation. This is the full read-tool surface
    /// the MCP handlers use; each method dispatches to whichever transport was
    /// selected once per request.
    pub(crate) async fn get_item(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<crate::zotero::contracts::Item>, ReadError> {
        let resp = match self {
            SelectedReadService::Local(svc) => svc.get_item(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item(item_key).await,
        }?;
        Ok(VersionedResponse {
            data: crate::zotero::contracts::Item::from(resp.data),
            library_version: resp.library_version,
            total_results: resp.total_results,
            server_id: resp.server_id,
        })
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn get_items(
        &self,
        item_keys: &[String],
    ) -> Result<(Vec<zotero_web::types::Item>, Vec<crate::zotero::contracts::PartialFailure>, Option<i64>), ReadError>
    {
        match self {
            SelectedReadService::Local(svc) => svc.get_items(item_keys).await,
            SelectedReadService::Remote(svc) => svc.get_items(item_keys).await,
        }
    }

    pub(crate) async fn get_items_with_expansions(
        &self,
        item_keys: &[String],
        include_notes: bool,
        include_attachments: bool,
        fulltext_mode: FulltextMode,
    ) -> Result<(Vec<ItemBundle>, Vec<crate::zotero::contracts::PartialFailure>, Vec<String>, Option<i64>), ReadError>
    {
        match self {
            SelectedReadService::Local(svc) => {
                svc.get_items_with_expansions(item_keys, include_notes, include_attachments, fulltext_mode).await
            }
            SelectedReadService::Remote(svc) => {
                svc.get_items_with_expansions(item_keys, include_notes, include_attachments, fulltext_mode).await
            }
        }
    }

    pub(crate) async fn resolve_attachment_target(
        &self,
        parent_item_key: &str,
        selection_mode: AttachmentSelectionMode,
    ) -> Result<String, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.resolve_attachment_target(parent_item_key, selection_mode).await,
            SelectedReadService::Remote(svc) => svc.resolve_attachment_target(parent_item_key, selection_mode).await,
        }
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn get_item_children(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_item_children(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item_children(item_key).await,
        }
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn get_item_children_filtered(
        &self,
        item_key: &str,
        item_type_filter: Option<&str>,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_item_children_filtered(item_key, item_type_filter).await,
            SelectedReadService::Remote(svc) => svc.get_item_children_filtered(item_key, item_type_filter).await,
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn search_items(
        &self,
        query: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.search_items(query).await,
            SelectedReadService::Remote(svc) => svc.search_items(query).await,
        }
    }

    pub(crate) async fn search_items_advanced(
        &self,
        params: &SearchParams<'_>,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Item>>, ReadError> {
        let resp = match self {
            SelectedReadService::Local(svc) => svc.search_items_advanced(params).await,
            SelectedReadService::Remote(svc) => svc.search_items_advanced(params).await,
        }?;
        Ok(VersionedResponse {
            data: resp.data.into_iter().map(crate::zotero::contracts::Item::from).collect(),
            library_version: resp.library_version,
            total_results: resp.total_results,
            server_id: resp.server_id,
        })
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn list_collections(
        &self,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Collection>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.list_collections().await,
            SelectedReadService::Remote(svc) => svc.list_collections().await,
        }
    }

    pub(crate) async fn list_collections_paged(
        &self,
        params: &CollectionListParams<'_>,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Collection>>, ReadError> {
        let resp = match self {
            SelectedReadService::Local(svc) => svc.list_collections_paged(params).await,
            SelectedReadService::Remote(svc) => svc.list_collections_paged(params).await,
        }?;
        Ok(VersionedResponse {
            data: resp.data.into_iter().map(crate::zotero::contracts::Collection::from).collect(),
            library_version: resp.library_version,
            total_results: resp.total_results,
            server_id: resp.server_id,
        })
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn get_collection_items(
        &self,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_collection_items(collection_key).await,
            SelectedReadService::Remote(svc) => svc.get_collection_items(collection_key).await,
        }
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) async fn list_tags(&self) -> Result<VersionedResponse<Vec<zotero_web::types::Tag>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.list_tags().await,
            SelectedReadService::Remote(svc) => svc.list_tags().await,
        }
    }

    pub(crate) async fn list_tags_paged(
        &self,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Tag>>, ReadError> {
        let resp = match self {
            SelectedReadService::Local(svc) => svc.list_tags_paged(params).await,
            SelectedReadService::Remote(svc) => svc.list_tags_paged(params).await,
        }?;
        Ok(VersionedResponse {
            data: resp.data.into_iter().map(crate::zotero::contracts::Tag::from).collect(),
            library_version: resp.library_version,
            total_results: resp.total_results,
            server_id: resp.server_id,
        })
    }

    pub(crate) async fn get_item_fulltext(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<crate::zotero::contracts::FulltextContent>, ReadError> {
        let resp = match self {
            SelectedReadService::Local(svc) => svc.get_item_fulltext(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item_fulltext(item_key).await,
        }?;
        Ok(VersionedResponse {
            data: crate::zotero::contracts::FulltextContent::from(resp.data),
            library_version: resp.library_version,
            total_results: resp.total_results,
            server_id: resp.server_id,
        })
    }
}

/// A selected write-backed service, retaining the remote (web-API) transport.
///
/// `write_service()` returns one of these so callers (the MCP layer) can issue
/// batch write operations through a concrete remote-only facade without seeing
/// the underlying client or generic service types. Writes are remote-only
/// (`ARCHITECTURE.md` invariant #3).
pub struct SelectedWriteService<'a>(&'a ZoteroService<RemoteClient<Authenticated>>);

impl<'a> SelectedWriteService<'a> {
    pub(crate) fn new(svc: &'a ZoteroService<RemoteClient<Authenticated>>) -> Self {
        Self(svc)
    }

    /// Executes a batch of item operations.
    pub async fn execute_item_operations(
        &self,
        operations: &[crate::zotero::contracts::ItemOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        self.0.execute_item_operations(operations, options).await
    }

    /// Executes a batch of collection operations.
    pub async fn execute_collection_operations(
        &self,
        operations: &[crate::zotero::contracts::CollectionOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        self.0.execute_collection_operations(operations, options).await
    }

    /// Executes a batch of attachment operations.
    pub async fn execute_attachment_operations(
        &self,
        operations: &[crate::zotero::contracts::AttachmentOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        self.0.execute_attachment_operations(operations, options).await
    }

    /// Patches an item (used by lower-level write tests).
    pub async fn patch_item(
        &self,
        item_key: &str,
        version: i64,
        patch: zotero_web::types::ItemPatch,
    ) -> Result<WriteResult, WriteError> {
        self.0.patch_item(item_key, version, patch).await
    }

    /// Creates a new item (used by lower-level write tests).
    pub async fn create_item(
        &self,
        item: zotero_web::types::ItemData,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        self.0.create_item(item, library_version).await
    }

    /// Deletes an item (used by lower-level write tests).
    pub async fn delete_item(&self, item_key: &str, version: i64) -> Result<WriteResult, WriteError> {
        self.0.delete_item(item_key, version).await
    }

    /// Creates a note item (used by lower-level write tests).
    pub async fn create_note(
        &self,
        parent_item_key: &str,
        note_html: &str,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        self.0.create_note(parent_item_key, note_html, library_version).await
    }
}

/// Sole owner of Zotero interaction configuration, verified typed clients, and
/// read/write service selection.
///
/// `ZoteroDriver` owns the active configuration-derived interaction state,
/// constructs and caches only verified typed clients (`LocalClient<Validated>`
/// / `RemoteClient<Authenticated>`) that are valid for the active
/// configuration, retains the active library identity, and exposes
/// `read_service()` / `write_service()` selection used by the MCP layer and
/// future Zotero-backed tool modules.
#[derive(Clone)]
pub struct ZoteroDriver {
    /// Validated local read service, when the local transport is enabled and
    /// health-checked.
    local: Option<ZoteroService<LocalClient<Validated>>>,
    /// Authenticated remote service, when the remote transport is enabled and
    /// verified. Serves both read fallback and writes.
    remote: Option<ZoteroService<RemoteClient<Authenticated>>>,
    // FIX: This should be held by the services instead or a config field. This seems to be a duplication. <12-11-2026>
    /// Retained non-secret interaction configuration and library identity for
    /// this driver (the single source of library context).
    context: DriverContext,
    /// Validated domain identity used by the semantic indexing facade.
    indexing_library: crate::zotero::indexing_source::LibraryIdentity,
    /// The transport enablement the driver was constructed with.
    enablement: TransportEnablement,
}

// FIX: Is this not derivable? <12-11-2026>
impl fmt::Debug for ZoteroDriver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ZoteroDriver")
            .field("library", &self.indexing_library)
            .field("local_read_available", &self.local.is_some())
            .field("web_read_available", &self.remote.is_some())
            .field("enablement", &self.enablement)
            .finish()
    }
}

/// Non-secret Zotero interaction configuration retained by the driver.
///
/// Deliberately excludes the API key (secret) while retaining the transport
/// and library context that future Zotero-backed tool families need to reuse.
/// This is the single retained representation of the active library and
/// transport configuration; library identity is derived from it (see
/// [`DriverContext::library_identity`]).
#[derive(Debug, Clone)]
pub struct DriverContext {
    /// Local API base URL.
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub local_base_url: String,
    /// Web API base URL.
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub web_base_url: String,
    /// Library type: `"users"` or `"groups"`.
    pub library_type: String,
    /// Library ID.
    pub library_id: String,
}

impl DriverContext {
    /// The active library identity, derived from this retained context.
    pub fn library_identity(&self) -> LibraryIdentity {
        LibraryIdentity {
            library_type: self.library_type.clone(),
            id: self.library_id.clone(),
        }
    }
}

impl ZoteroDriver {
    /// Constructs the driver for the active configuration with the given
    /// transport enablement.
    ///
    /// Performs local health validation and remote authentication/verification
    /// asynchronously. A failed enabled local transport logs an error and still
    /// evaluates the enabled remote transport; a failed enabled remote
    /// transport logs a warning and retains a validated local read service when
    /// one exists. Neither log exposes the API key.
    ///
    /// Returns a [`DriverError::Config`] when the active library ID is not a
    /// parseable integer; a malformed configuration must not silently become a
    /// different (e.g. library `0`) target.
    pub async fn new(config: &ZoteroConfig, enablement: TransportEnablement) -> Result<Self, DriverError> {
        Self::new_with_policies(config, enablement, &ClientPolicies::default()).await
    }

    /// Constructs the driver with an explicit per-transport policy
    /// configuration, injected from a future application configuration system;
    /// defaults are supplied by [`ClientPolicies::default`].
    pub async fn new_with_policies(
        config: &ZoteroConfig,
        enablement: TransportEnablement,
        policies: &ClientPolicies,
    ) -> Result<Self, DriverError> {
        let library_id = crate::zotero::contracts::parse_library_id(&config.library_id)
            .map_err(|e| DriverError::Config(e.to_string()))?;
        let library_type = crate::zotero::indexing_source::LibraryType::parse_canonical(&config.library_type)
            .ok_or_else(|| DriverError::Config("library type must be users or groups".to_owned()))?;
        let indexing_library_id = u64::try_from(library_id)
            .map_err(|error| DriverError::Config(format!("library ID is not a non-negative integer: {error}")))?;
        let indexing_library = crate::zotero::indexing_source::LibraryIdentity::new(library_type, indexing_library_id);
        let context = DriverContext {
            local_base_url: config.local_base_url.clone(),
            web_base_url: config.web_base_url.clone(),
            library_type: config.library_type.clone(),
            library_id: config.library_id.clone(),
        };
        // Structured fields attached to every verification log so the startup
        // state is debuggable in context. The API key is never logged verbatim;
        // only its cloaked form (first 3 chars) may appear, and only in the
        // summary, never in per-backend failure logs.
        let scope = (tracing::field::display(&config.library_type), tracing::field::display(&config.library_id));

        let mut local = None;
        let mut remote = None;

        // Local transport: validate if enabled.
        if enablement.local {
            let inner = build_client(Source::Local, &config.local_base_url, policies);
            let client: LocalClient<()> = LocalClient {
                inner,
                _state: PhantomData,
            };
            match client.validate(&config.library_type, library_id).await {
                Ok(validated) => {
                    tracing::debug!(
                        source = "local",
                        stage = "validation",
                        library_type = scope.0,
                        library_id = scope.1,
                        base_url = %config.local_base_url,
                        "local Zotero transport validated"
                    );
                    local = Some(ZoteroService::new(validated, config, library_id));
                }
                Err(e) => {
                    tracing::error!(
                        source = "local",
                        stage = "validation",
                        library_type = scope.0,
                        library_id = scope.1,
                        base_url = %config.local_base_url,
                        error = %e,
                        "local Zotero transport validation failed"
                    );
                }
            }
        }

        // Remote transport: authenticate if enabled and an API key is present.
        if enablement.remote {
            if let Some(api_key) = config.api_key() {
                let inner = build_client(Source::Remote, &config.web_base_url, policies);
                let client: RemoteClient<()> = RemoteClient {
                    inner,
                    _state: PhantomData,
                };
                match client.authenticate(api_key, &config.library_type, library_id).await {
                    Ok(authenticated) => {
                        tracing::debug!(
                            source = "remote",
                            stage = "verification",
                            library_type = scope.0,
                            library_id = scope.1,
                            "remote Zotero transport verified"
                        );
                        remote = Some(ZoteroService::new(authenticated, config, library_id));
                    }
                    Err(e) => {
                        tracing::warn!(
                            source = "remote",
                            stage = "verification",
                            library_type = scope.0,
                            library_id = scope.1,
                            base_url = %config.web_base_url,
                            error = %e,
                            "remote Zotero transport verification failed"
                        );
                    }
                }
            } else {
                tracing::warn!(source = "remote", "remote Zotero transport disabled: no API key configured");
            }
        }

        // Startup summary: makes a subsequent "no usable Zotero read backend"
        // tool error explainable by recording exactly which backends are
        // available now and why any are missing. This is the observable record
        // for the eager-on-startup verification design.
        let (local_state, remote_state) = (local.is_some(), remote.is_some());
        tracing::info!(
            library_type = scope.0,
            library_id = scope.1,
            api_key = %crate::integrations::cloak_secret(config.api_key()),
            local = local_state,
            remote = remote_state,
            read = local_state || remote_state,
            write = remote_state,
            "Zotero backend verification complete"
        );

        Ok(Self {
            local,
            remote,
            context,
            indexing_library,
            enablement,
        })
    }

    /// Returns the active library identity for tool-result `context`, derived
    /// from the retained driver context.
    pub fn library_identity(&self) -> LibraryIdentity {
        self.context.library_identity()
    }

    /// Selects a read service, preferring a validated enabled local backend and
    /// falling back to an authenticated enabled remote backend.
    ///
    /// Selection occurs once per call. If neither usable read path exists, a
    /// no-usable-read-backend error is returned (the MCP layer maps it to an
    /// actionable internal error without a successful envelope).
    pub fn read_service(&self) -> Result<SelectedReadService<'_>, DriverError> {
        if let Some(local) = &self.local {
            return Ok(SelectedReadService::Local(local));
        }
        if let Some(remote) = &self.remote {
            return Ok(SelectedReadService::Remote(remote));
        }
        Err(DriverError::NoReadBackend)
    }

    /// Returns the remote write-capable service behind the selected write facade.
    ///
    /// Local availability never changes write routing; writes are remote-only.
    pub fn write_service(&self) -> Result<SelectedWriteService<'_>, DriverError> {
        self.remote.as_ref().map(SelectedWriteService::new).ok_or(DriverError::NoWriteBackend)
    }

    /// Resolves one indexing parent item through the selected read transport
    /// (local-first policy at the driver level).
    pub(crate) async fn resolve_indexing_parent(
        &self,
        selector: &crate::zotero::indexing_source::ItemSelector,
    ) -> Result<crate::zotero::indexing_source::ResolvedParentItem, crate::zotero::indexing_service::IndexingSourceError>
    {
        use crate::zotero::indexing_service::IndexingSourceReads;
        if let Some(local) = &self.local {
            match local.resolve_parent_item(selector).await {
                Ok(parent) => return Ok(parent),
                Err(error) if self.remote.is_some() && indexing_read_may_fallback_to_web(&error) => {}
                Err(error) => return Err(error),
            }
        }
        match &self.remote {
            Some(remote) => remote.resolve_parent_item(selector).await,
            None => Err(indexing_no_read_backend()),
        }
    }

    /// Resolves the compatible PDF attachment for one parent with the
    /// local-to-Web fallback policy: the local transport probes the file
    /// redirect first; only after a structured local unavailability does the
    /// authenticated Web transport yield the binary source. When `allow_web`
    /// is false, a local unavailability is returned unchanged.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) async fn resolve_indexing_attachment(
        &self,
        library: crate::zotero::indexing_source::LibraryIdentity,
        parent: &crate::zotero::indexing_source::ResolvedParentItem,
        allow_web: bool,
    ) -> Result<
        crate::zotero::indexing_source::ResolvedAttachmentTarget,
        crate::zotero::indexing_service::IndexingSourceError,
    > {
        use crate::zotero::indexing::IndexingSource;
        use crate::zotero::indexing_service::IndexingSourceError;

        if library != self.indexing_library {
            return Err(IndexingSourceError::Decode(
                "attachment resolution library does not match the configured Zotero driver".to_owned(),
            ));
        }
        let resolutions = self.attachment_metadata(parent).await?;
        let selected = if parent.selected_attachment_key.is_some() {
            let resolution = resolutions.into_iter().next().ok_or_else(|| IndexingSourceError::SourceUnavailable {
                outcome: crate::zotero::indexing_source::SourceOutcome::RetryablyUnavailable {
                    reason: format!(
                        "pinned attachment {} has no fresh metadata outcome",
                        parent.selected_attachment_key.as_deref().unwrap_or("<unknown>")
                    ),
                },
            })?;
            resolution.result?
        } else {
            let mut compatible: Vec<_> =
                resolutions.into_iter().filter_map(|resolution| resolution.result.ok()).collect();
            compatible.sort_by(|left, right| left.key.cmp(&right.key));
            match compatible.as_slice() {
                [] => return Err(IndexingSourceError::NoCompatibleAttachment(parent.key.clone())),
                [one] => one.clone(),
                many => {
                    return Err(IndexingSourceError::AmbiguousAttachment(
                        parent.key.clone(),
                        many.iter().map(|metadata| metadata.key.as_str()).collect::<Vec<_>>().join(", "),
                    ));
                }
            }
        };

        if allow_web {
            self.resolve_attachment_bytes(&selected).await
        } else if let Some(local) = &self.local {
            use crate::zotero::indexing_service::IndexingSourceReads;
            local.resolve_attachment_bytes(library, &selected).await
        } else {
            Err(IndexingSourceError::SourceUnavailable {
                outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
            })
        }
    }
}

fn indexing_no_read_backend() -> crate::zotero::indexing_service::IndexingSourceError {
    crate::zotero::indexing_service::IndexingSourceError::Api(crate::integrations::ZoteroApiError::Config(
        "no usable Zotero indexing read backend".to_owned(),
    ))
}

fn indexing_read_may_fallback_to_web(error: &crate::zotero::indexing_service::IndexingSourceError) -> bool {
    use crate::integrations::ZoteroApiError;
    use crate::zotero::indexing_service::IndexingSourceError;

    fn api_failure_may_fallback(error: &ZoteroApiError) -> bool {
        match error {
            ZoteroApiError::Http(_) => true,
            ZoteroApiError::Api {
                status,
                ..
            } => *status == 401 || *status == 403 || *status == 404 || *status == 429 || *status >= 500,
            ZoteroApiError::Config(_) => false,
        }
    }

    match error {
        IndexingSourceError::Read(error) => api_failure_may_fallback(&error.0),
        IndexingSourceError::Api(error) => api_failure_may_fallback(error),
        IndexingSourceError::Transport(_) => true,
        IndexingSourceError::SourceUnavailable {
            outcome,
        } => source_outcome_may_fallback_to_web(outcome),
        _ => false,
    }
}

fn source_outcome_may_fallback_to_web(outcome: &crate::zotero::indexing_source::SourceOutcome) -> bool {
    use crate::zotero::indexing_source::SourceOutcome;
    matches!(
        outcome,
        SourceOutcome::RetryablyUnavailable { .. } | SourceOutcome::MissingBytes { .. } | SourceOutcome::NotConfigured
    )
}

// RPITIT signatures preserve the explicit `Send` contract required by the
// runtime facade; writing `async fn` here would erase that bound.
#[allow(clippy::manual_async_fn)]
impl crate::zotero::indexing::IndexingSource for ZoteroDriver {
    fn library(&self) -> crate::zotero::indexing_source::LibraryIdentity {
        self.indexing_library
    }

    fn resolve_parent<'a>(
        &'a self,
        selector: &'a crate::zotero::indexing_source::ItemSelector,
    ) -> impl Future<
        Output = Result<
            crate::zotero::indexing_source::ResolvedParentItem,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move { self.resolve_indexing_parent(selector).await }
    }

    fn collection_parents<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Future<
        Output = Result<
            Vec<crate::zotero::indexing_source::ResolvedParentItem>,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::IndexingSourceReads;
            if let Some(local) = &self.local {
                match local.resolve_collection_parents_by_name(name).await {
                    Ok(parents) => return Ok(parents),
                    Err(error) if self.remote.is_some() && indexing_read_may_fallback_to_web(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            match &self.remote {
                Some(remote) => remote.resolve_collection_parents_by_name(name).await,
                None => Err(indexing_no_read_backend()),
            }
        }
    }

    fn all_parents(
        &self,
    ) -> impl Future<
        Output = Result<
            Vec<crate::zotero::indexing_source::ResolvedParentItem>,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send {
        async move {
            use crate::zotero::indexing_service::IndexingSourceReads;
            if let Some(local) = &self.local {
                match local.resolve_all_parent_items().await {
                    Ok(parents) => return Ok(parents),
                    Err(error) if self.remote.is_some() && indexing_read_may_fallback_to_web(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            match &self.remote {
                Some(remote) => remote.resolve_all_parent_items().await,
                None => Err(indexing_no_read_backend()),
            }
        }
    }

    fn attachment_metadata<'a>(
        &'a self,
        parent: &'a crate::zotero::indexing_source::ResolvedParentItem,
    ) -> impl Future<
        Output = Result<
            Vec<crate::zotero::indexing_service::AttachmentMetadataResolution>,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::IndexingSourceReads;
            if let Some(local) = &self.local {
                match local.resolve_attachment_metadata(self.indexing_library, parent).await {
                    Ok(metadata) => return Ok(metadata),
                    Err(error) if self.remote.is_some() && indexing_read_may_fallback_to_web(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            match &self.remote {
                Some(remote) => remote.resolve_attachment_metadata(self.indexing_library, parent).await,
                None => Err(indexing_no_read_backend()),
            }
        }
    }

    fn resolve_attachment_bytes<'a>(
        &'a self,
        metadata: &'a crate::zotero::indexing_source::ResolvedAttachmentMetadata,
    ) -> impl Future<
        Output = Result<
            crate::zotero::indexing_source::ResolvedAttachmentTarget,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::{IndexingSourceError, IndexingSourceReads};
            use crate::zotero::indexing_source::SourceOutcome;

            if metadata.freshness.library != self.indexing_library
                || metadata.key != metadata.freshness.attachment_key
                || metadata.payload.key.as_deref() != Some(metadata.key.as_str())
                || metadata.payload.parent_item.as_deref() != Some(metadata.parent_key.as_str())
            {
                return Err(IndexingSourceError::Decode(
                    "attachment metadata does not belong to this configured library".to_owned(),
                ));
            }
            let web_eligible = matches!(metadata.payload.link_mode.as_deref(), Some("imported_file" | "imported_url"));
            if let Some(local) = &self.local {
                match local.resolve_attachment_bytes(self.indexing_library, metadata).await {
                    Ok(target) => return Ok(target),
                    Err(error)
                        if web_eligible && self.remote.is_some() && indexing_read_may_fallback_to_web(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            match &self.remote {
                Some(remote) if web_eligible => remote.resolve_attachment_bytes(self.indexing_library, metadata).await,
                Some(_) => Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::NotConfigured,
                }),
                None => Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::NotConfigured,
                }),
            }
        }
    }

    fn open_web_stream<'a>(
        &'a self,
        target: &'a crate::zotero::indexing_source::ResolvedAttachmentTarget,
    ) -> impl Future<
        Output = Result<
            futures::stream::BoxStream<'static, Result<bytes::Bytes, std::io::Error>>,
            crate::zotero::indexing_source::SourceOutcome,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::IndexingSourceReads;
            use crate::zotero::indexing_source::{AttachmentSource, SourceOutcome};

            let version = u64::try_from(target.version.0).ok();
            let web_descriptor_matches = match &target.source {
                AttachmentSource::WebBinary {
                    filename,
                    content_type,
                    byte_length,
                } => {
                    filename == &target.filename
                        && content_type == &target.media.declared
                        && byte_length == &target.freshness.byte_length
                }
                AttachmentSource::LocalStored {
                    ..
                } => false,
            };
            let valid = web_descriptor_matches
                && target.freshness.library == self.indexing_library
                && target.freshness.attachment_key == target.key
                && target.freshness.filename == target.filename.as_deref().unwrap_or_default()
                && target.payload.key.as_deref() == Some(target.key.as_str())
                && target.payload.parent_item.as_deref() == Some(target.parent_key.as_str())
                && target.payload.item_type.as_deref() == Some("attachment")
                && target.payload.version == version
                && target.payload.link_mode == target.link_mode
                && target.payload.content_type == target.media.declared
                && target.media.is_pdf_extraction_target()
                && matches!(target.link_mode.as_deref(), Some("imported_file" | "imported_url"));
            if !valid {
                return Err(SourceOutcome::IncompatibleAttachment {
                    reason: "Web stream descriptor does not match an eligible stored attachment".to_owned(),
                });
            }
            match &self.remote {
                Some(remote) => remote.open_web_binary_stream(&target.key).await,
                None => Err(SourceOutcome::NotConfigured),
            }
        }
    }
}

#[allow(clippy::manual_async_fn)]
impl crate::zotero::indexing::IndexingReconciliationSource for ZoteroDriver {
    fn read_reconciliation<'a>(
        &'a self,
        source: crate::zotero::indexing_source::ObservationSource,
        since: i64,
    ) -> impl Future<
        Output = Result<
            crate::zotero::indexing_service::ReconciliationObservations,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::{IndexingSourceError, IndexingSourceReads};
            match source {
                crate::zotero::indexing_source::ObservationSource::Local => match &self.local {
                    Some(local) => local.read_reconciliation(since).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
                crate::zotero::indexing_source::ObservationSource::Web => match &self.remote {
                    Some(remote) => remote.read_reconciliation(since).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
            }
        }
    }

    fn fetch_changed_items<'a>(
        &'a self,
        source: crate::zotero::indexing_source::ObservationSource,
        keys: &'a [String],
    ) -> impl Future<
        Output = Result<
            Vec<crate::zotero::indexing_service::ChangedItem>,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::{IndexingSourceError, IndexingSourceReads};
            match source {
                crate::zotero::indexing_source::ObservationSource::Local => match &self.local {
                    Some(local) => local.fetch_changed_items(keys).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
                crate::zotero::indexing_source::ObservationSource::Web => match &self.remote {
                    Some(remote) => remote.fetch_changed_items(keys).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
            }
        }
    }

    fn fetch_changed_collections<'a>(
        &'a self,
        source: crate::zotero::indexing_source::ObservationSource,
        keys: &'a [String],
    ) -> impl Future<
        Output = Result<
            Vec<crate::zotero::indexing_service::ChangedCollection>,
            crate::zotero::indexing_service::IndexingSourceError,
        >,
    > + Send
    + 'a {
        async move {
            use crate::zotero::indexing_service::{IndexingSourceError, IndexingSourceReads};
            match source {
                crate::zotero::indexing_source::ObservationSource::Local => match &self.local {
                    Some(local) => local.fetch_changed_collections(keys).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
                crate::zotero::indexing_source::ObservationSource::Web => match &self.remote {
                    Some(remote) => remote.fetch_changed_collections(keys).await,
                    None => Err(IndexingSourceError::SourceUnavailable {
                        outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured,
                    }),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::marker::PhantomData;
    use std::num::NonZeroU64;

    use crate::integrations::{LAST_MODIFIED_VERSION_HEADER, ZoteroConfig};
    use crate::zotero::generated::zotero_web::types;

    use crate::zotero::client::no_throttle_no_backoff_policies;
    use tracing_test::traced_test;

    use super::{
        DriverError, LocalClient, RemoteClient, SelectedReadService, Source, TransportEnablement, ZoteroDriver,
        build_client,
    };

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    fn config_at(url: &str, api_key: Option<&str>) -> ZoteroConfig {
        config_at_urls(url, url, api_key)
    }

    fn config_at_urls(local_url: &str, web_url: &str, api_key: Option<&str>) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: local_url.to_owned(),
            web_base_url: web_url.to_owned(),
            api_key: api_key.map(str::to_owned),
            library_id: "0".to_owned(),
            library_type: "users".to_owned(),
        }
    }

    fn mock_versions_ok_local(server: &httpmock::MockServer) {
        let limit = NonZeroU64::new(1).expect("1 is non-zero");
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
        });
    }

    fn mock_versions_ok_remote(server: &httpmock::MockServer, api_key: &str) {
        let limit = NonZeroU64::new(1).expect("1 is non-zero");
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Json)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
        });
    }

    fn mock_get_current_key_ok(server: &httpmock::MockServer, api_key: &str) {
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
    }

    #[tokio::test]
    async fn local_health_check_uses_json_format_and_deserializes_populated_array() {
        // Regression for the local read-backend failure: the health check used
        // `format=versions`, which returns a key→version JSON *object* that the
        // generated SDK (typed as `Vec<Item>`) cannot deserialize, surfacing as
        // `invalid response payload`. The check must use `format=json` so the
        // body is an array of `Item`s.
        //
        // Serve a realistic populated `format=json` array (the real Zotero
        // shape), not an empty array, so actual Item deserialization runs.
        let server = httpmock::MockServer::start();
        let limit = NonZeroU64::new(1).expect("1 is non-zero");
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            then.into_inner()
                .json_body(serde_json::json!([{
                    "key": "FRT5DEPM",
                    "version": 9510,
                    "data": { "itemType": "journalArticle", "title": "Test" }
                }]))
                .header(LAST_MODIFIED_VERSION_HEADER, "9634");
        });

        let local = LocalClient::<()> {
            inner: build_client(Source::Local, &server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        let _ = local
            .validate("users", 0)
            .await
            .expect("local health check must succeed against a populated format=json array");
    }

    #[tokio::test]
    async fn typed_local_client_validate_success_and_failure_paths() {
        let ok_server = httpmock::MockServer::start();
        mock_versions_ok_local(&ok_server);
        let local_unvalidated = LocalClient::<()> {
            inner: build_client(Source::Local, &ok_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        local_unvalidated
            .validate("users", 0)
            .await
            .expect("local validation should succeed with 200 + version header");

        let missing_header_server = httpmock::MockServer::start();
        let limit = NonZeroU64::new(1).expect("1 is non-zero");
        missing_header_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty);
        });
        let missing_header_client = LocalClient::<()> {
            inner: build_client(Source::Local, &missing_header_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        let missing_header_err = match missing_header_client.validate("users", 0).await {
            Ok(_) => panic!("missing Last-Modified-Version must fail local validation"),
            Err(err) => err,
        };
        assert!(missing_header_err.to_string().contains("Last-Modified-Version"));

        let status_fail_server = httpmock::MockServer::start();
        status_fail_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        let status_fail_client = LocalClient::<()> {
            inner: build_client(Source::Local, &status_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        assert!(status_fail_client.validate("users", 0).await.is_err());
    }

    #[tokio::test]
    async fn typed_remote_authenticate_success_and_failure_paths() {
        let api_key = "test-key";

        let ok_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&ok_server, api_key);
        mock_versions_ok_remote(&ok_server, api_key);
        let remote_unauthed = RemoteClient::<()> {
            inner: build_client(Source::Remote, &ok_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        remote_unauthed
            .authenticate(api_key, "users", 0)
            .await
            .expect("remote auth should succeed with key check and versions check");

        let key_fail_server = httpmock::MockServer::start();
        key_fail_server.get_current_key(|when, then| {
            when.zotero_api_key(api_key).zotero_api_version(3);
            then.into_inner().status(401);
        });
        let key_fail_client = RemoteClient::<()> {
            inner: build_client(Source::Remote, &key_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        assert!(key_fail_client.authenticate(api_key, "users", 0).await.is_err());

        let library_fail_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&library_fail_server, api_key);
        library_fail_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        let library_fail_client = RemoteClient::<()> {
            inner: build_client(Source::Remote, &library_fail_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        assert!(library_fail_client.authenticate(api_key, "users", 0).await.is_err());

        let missing_header_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&missing_header_server, api_key);
        missing_header_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_key(api_key)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty);
        });
        let missing_header_client = RemoteClient::<()> {
            inner: build_client(Source::Remote, &missing_header_server.base_url(), &no_throttle_no_backoff_policies()),
            _state: PhantomData,
        };
        let err = match missing_header_client.authenticate(api_key, "users", 0).await {
            Ok(_) => panic!("missing Last-Modified-Version must fail remote auth"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("Last-Modified-Version"));
    }

    #[tokio::test]
    async fn read_service_selection_honors_enablement_and_fallback_rules() {
        let api_key = "test-key";

        let local_only_server = httpmock::MockServer::start();
        mock_versions_ok_local(&local_only_server);
        let local_only = ZoteroDriver::new(
            &config_at(&local_only_server.base_url(), Some(api_key)),
            TransportEnablement {
                local: true,
                remote: false,
            },
        )
        .await
        .expect("driver should construct");
        match local_only.read_service().expect("local backend should be available") {
            SelectedReadService::Local(_) => {}
            SelectedReadService::Remote(_) => panic!("local-only enablement must select local read backend"),
        }

        let remote_only_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&remote_only_server, api_key);
        mock_versions_ok_remote(&remote_only_server, api_key);
        let remote_only = ZoteroDriver::new(
            &config_at(&remote_only_server.base_url(), Some(api_key)),
            TransportEnablement {
                local: false,
                remote: true,
            },
        )
        .await
        .expect("driver should construct");
        match remote_only.read_service().expect("remote backend should be available") {
            SelectedReadService::Remote(_) => {}
            SelectedReadService::Local(_) => panic!("remote-only enablement must select remote read backend"),
        }

        let disabled = ZoteroDriver::new(
            &config_at("http://127.0.0.1:1", Some(api_key)),
            TransportEnablement {
                local: false,
                remote: false,
            },
        )
        .await
        .expect("driver should construct even with both transports disabled");
        assert!(matches!(disabled.read_service(), Err(DriverError::NoReadBackend)));

        let local_fail_server = httpmock::MockServer::start();
        local_fail_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        let remote_ok_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&remote_ok_server, api_key);
        mock_versions_ok_remote(&remote_ok_server, api_key);
        let local_fail_remote_ok = ZoteroDriver::new(
            &config_at_urls(&local_fail_server.base_url(), &remote_ok_server.base_url(), Some(api_key)),
            TransportEnablement::all(),
        )
        .await
        .expect("driver should construct");
        match local_fail_remote_ok.read_service().expect("remote fallback should be selected") {
            SelectedReadService::Remote(_) => {}
            SelectedReadService::Local(_) => panic!("local failure should fall back to authenticated remote"),
        }

        let local_ok_server = httpmock::MockServer::start();
        mock_versions_ok_local(&local_ok_server);
        let remote_fail_server = httpmock::MockServer::start();
        remote_fail_server.get_current_key(|when, then| {
            when.zotero_api_key(api_key).zotero_api_version(3);
            then.into_inner().status(401);
        });
        let local_ok_remote_fail = ZoteroDriver::new(
            &config_at_urls(&local_ok_server.base_url(), &remote_fail_server.base_url(), Some(api_key)),
            TransportEnablement::all(),
        )
        .await
        .expect("driver should construct");
        match local_ok_remote_fail.read_service().expect("validated local should be retained") {
            SelectedReadService::Local(_) => {}
            SelectedReadService::Remote(_) => panic!("remote auth failure must retain validated local backend"),
        }
    }

    #[tokio::test]
    async fn indexing_attachment_local_unavailability_falls_back_to_web_binary() {
        let api_key = "test-key";
        // Both transports validate up front; the LOCAL file redirect dangles
        // while the authenticated WEB transport resolves the binary source.
        let local_server = httpmock::MockServer::start();
        mock_versions_ok_local(&local_server);
        local_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&driver_parent_item()).into_inner();
        });
        local_server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&vec![driver_pdf_attachment()]).into_inner();
        });
        let local_file_mock = local_server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(404);
        });

        let web_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&web_server, api_key);
        mock_versions_ok_remote(&web_server, api_key);
        web_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&driver_parent_item()).into_inner();
        });
        web_server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&vec![driver_pdf_attachment()]).into_inner();
        });

        let driver = ZoteroDriver::new(
            &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
            TransportEnablement::all(),
        )
        .await
        .expect("driver should construct with validated local and remote");

        let selector = crate::zotero::indexing_source::ItemSelector::Key("PARENTAB".to_owned());
        let parent = driver.resolve_indexing_parent(&selector).await.expect("the parent resolves");

        let library =
            crate::zotero::indexing_source::LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 0);
        let target = driver
            .resolve_indexing_attachment(library, &parent, true)
            .await
            .expect("a local missing-bytes outcome must fall back to the Web binary source");
        assert_eq!(target.key, "TARGET34");
        assert_eq!(target.source.kind(), "web-binary");
        local_file_mock.assert();
    }

    #[tokio::test]
    async fn indexing_source_facade_separates_metadata_resolution_and_web_stream_execution() {
        use crate::zotero::indexing::IndexingSource;
        use crate::zotero::indexing_source::{AttachmentSource, ItemSelector};
        use futures::StreamExt;

        let api_key = "facade-test-secret";
        let local_server = httpmock::MockServer::start();
        mock_versions_ok_local(&local_server);
        local_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&driver_parent_item()).into_inner();
        });
        local_server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&vec![driver_pdf_attachment()]).into_inner();
        });
        let local_file_probe = local_server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(404);
        });

        let web_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&web_server, api_key);
        mock_versions_ok_remote(&web_server, api_key);
        let web_download = web_server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(200).header("Content-Type", "application/pdf").body("%PDF-from-web");
        });
        let driver = ZoteroDriver::new(
            &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
            TransportEnablement::all(),
        )
        .await
        .expect("both configured source transports validate");

        assert_eq!(IndexingSource::library(&driver).library_id, 0);
        assert!(!format!("{driver:?}").contains(api_key), "Debug output must not reveal API credentials");
        let parent = driver
            .resolve_parent(&ItemSelector::Key("PARENTAB".to_owned()))
            .await
            .expect("parent metadata resolves locally");
        let mut attachment_metadata = driver.attachment_metadata(&parent).await.expect("metadata read succeeds");
        assert_eq!(attachment_metadata.len(), 1);
        let metadata = attachment_metadata
            .pop()
            .expect("one attachment resolution")
            .result
            .expect("fresh attachment metadata is valid");
        local_file_probe.assert_calls(0);
        web_download.assert_calls(0);

        let target = driver
            .resolve_attachment_bytes(&metadata)
            .await
            .expect("local missing bytes fall back to a deferred Web descriptor");
        assert!(matches!(target.source, AttachmentSource::WebBinary { .. }));
        local_file_probe.assert_calls(1);
        web_download.assert_calls(0);

        let stream = driver.open_web_stream(&target).await.expect("execution opens the Web stream");
        let chunks = stream.collect::<Vec<_>>().await;
        let bytes = chunks.into_iter().collect::<Result<Vec<_>, _>>().expect("plain byte chunks");
        assert_eq!(bytes.concat(), b"%PDF-from-web");
        web_download.assert_calls(1);
    }

    #[tokio::test]
    async fn indexing_parent_ambiguity_does_not_fall_back_to_a_different_web_match() {
        use crate::zotero::indexing::IndexingSource;
        use crate::zotero::indexing_source::ItemSelector;

        let api_key = "ambiguity-test-secret";
        let local_server = httpmock::MockServer::start();
        mock_versions_ok_local(&local_server);
        let second = types::Item {
            key: "PARENTXY".to_owned(),
            data: types::ReadItemData {
                key: Some("PARENTXY".to_owned()),
                ..driver_parent_item().data
            },
            ..driver_parent_item()
        };
        local_server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("q", "a paper")
                .query_param("qmode", "titleCreatorYear")
                .query_param("start", "0");
            then.status(200)
                .header("Total-Results", "2")
                .header("Content-Type", "application/json")
                .json_body(serde_json::to_value(vec![driver_parent_item(), second]).expect("serialize title results"));
        });

        let web_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&web_server, api_key);
        mock_versions_ok_remote(&web_server, api_key);
        let web_search = web_server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("q", "a paper");
            then.status(200)
                .header("Content-Type", "application/json")
                .json_body(serde_json::to_value(vec![driver_parent_item()]).expect("serialize title result"));
        });
        let driver = ZoteroDriver::new(
            &config_at_urls(&local_server.base_url(), &web_server.base_url(), Some(api_key)),
            TransportEnablement::all(),
        )
        .await
        .expect("both configured source transports validate");

        let error = driver
            .resolve_parent(&ItemSelector::parse("A paper"))
            .await
            .expect_err("local title ambiguity is a domain result, not a transport failure");
        assert!(matches!(error, crate::zotero::indexing_service::IndexingSourceError::AmbiguousTitle { .. }));
        web_search.assert_calls(0);
    }

    #[tokio::test]
    async fn reconciliation_forwarding_never_switches_an_unavailable_source_partition() {
        use crate::zotero::indexing::IndexingReconciliationSource;
        use crate::zotero::indexing_source::ObservationSource;

        let api_key = "partition-test-secret";
        let web_server = httpmock::MockServer::start();
        mock_get_current_key_ok(&web_server, api_key);
        mock_versions_ok_remote(&web_server, api_key);
        let driver = ZoteroDriver::new(
            &config_at(&web_server.base_url(), Some(api_key)),
            TransportEnablement {
                local: false,
                remote: true,
            },
        )
        .await
        .expect("Web source validates");

        fn unavailable<T>(result: Result<T, crate::zotero::indexing_service::IndexingSourceError>) -> bool {
            matches!(
                result,
                Err(crate::zotero::indexing_service::IndexingSourceError::SourceUnavailable {
                    outcome: crate::zotero::indexing_source::SourceOutcome::NotConfigured
                })
            )
        }
        assert!(unavailable(driver.read_reconciliation(ObservationSource::Local, 17).await));
        assert!(unavailable(driver.fetch_changed_items(ObservationSource::Local, &[]).await));
        assert!(unavailable(driver.fetch_changed_collections(ObservationSource::Local, &[]).await));
    }

    fn driver_parent_item() -> types::Item {
        types::Item {
            data: types::ReadItemData {
                item_type: "journalArticle".into(),
                key: Some("PARENTAB".into()),
                title: Some("A paper".into()),
                version: Some(3),
                ..Default::default()
            },
            key: "PARENTAB".into(),
            version: 3,
            ..Default::default()
        }
    }

    fn driver_pdf_attachment() -> types::Item {
        let mut item = driver_parent_item();
        item.key = "TARGET34".into();
        item.version = 2;
        item.data = types::ReadItemData {
            item_type: "attachment".into(),
            key: Some("TARGET34".into()),
            parent_item: Some("PARENTAB".into()),
            title: Some("A paper.pdf".into()),
            version: Some(2),
            link_mode: Some("imported_file".into()),
            content_type: Some("application/pdf".into()),
            filename: Some("A paper.pdf".into()),
            md5: Some("a1b2c3d4e5f60718293a4b5c6d7e8f90".into()),
            ..Default::default()
        };
        item
    }

    #[tokio::test]
    async fn write_service_is_remote_only_and_errors_without_authenticated_remote() {
        let api_key = "test-key";

        let ok_server = httpmock::MockServer::start();
        mock_versions_ok_local(&ok_server);
        mock_get_current_key_ok(&ok_server, api_key);
        mock_versions_ok_remote(&ok_server, api_key);
        let with_remote =
            ZoteroDriver::new(&config_at(&ok_server.base_url(), Some(api_key)), TransportEnablement::all())
                .await
                .expect("driver should construct");
        with_remote.write_service().expect("authenticated remote should enable writes");

        let no_remote = ZoteroDriver::new(
            &config_at(&ok_server.base_url(), Some(api_key)),
            TransportEnablement {
                local: true,
                remote: false,
            },
        )
        .await
        .expect("driver should construct");
        assert!(matches!(no_remote.write_service(), Err(DriverError::NoWriteBackend)));

        let auth_fail_server = httpmock::MockServer::start();
        mock_versions_ok_local(&auth_fail_server);
        auth_fail_server.get_current_key(|when, then| {
            when.zotero_api_key(api_key).zotero_api_version(3);
            then.into_inner().status(401);
        });
        let auth_fail =
            ZoteroDriver::new(&config_at(&auth_fail_server.base_url(), Some(api_key)), TransportEnablement::all())
                .await
                .expect("driver should construct");
        assert!(matches!(auth_fail.write_service(), Err(DriverError::NoWriteBackend)));
    }

    #[traced_test]
    #[tokio::test]
    async fn verification_failures_log_expected_levels_and_never_include_api_key() {
        let secret = "super-secret-api-key";
        let logs_contain_field = |field: &str, value: &str| {
            logs_contain(&format!("{field}={value}")) || logs_contain(&format!("{field}=\"{value}\""))
        };

        let local_fail_server = httpmock::MockServer::start();
        local_fail_server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            then.into_inner().status(500);
        });

        let _ = ZoteroDriver::new(
            &config_at(&local_fail_server.base_url(), Some(secret)),
            TransportEnablement {
                local: true,
                remote: false,
            },
        )
        .await
        .expect("driver should construct when local verification fails");

        let remote_fail_server = httpmock::MockServer::start();
        remote_fail_server.get_current_key(|when, then| {
            when.zotero_api_key(secret).zotero_api_version(3);
            then.into_inner().status(401);
        });

        let _ = ZoteroDriver::new(
            &config_at(&remote_fail_server.base_url(), Some(secret)),
            TransportEnablement {
                local: false,
                remote: true,
            },
        )
        .await
        .expect("driver should construct when remote verification fails");

        assert!(logs_contain("ERROR"), "local verification failure should log at ERROR level");
        assert!(logs_contain("WARN"), "remote verification failure should log at WARN level");
        assert!(logs_contain("local Zotero transport validation failed"), "expected local validation failure message");
        assert!(logs_contain_field("source", "local"), "expected source=local field");
        assert!(logs_contain_field("stage", "validation"), "expected stage=validation field");
        assert!(
            logs_contain("remote Zotero transport verification failed"),
            "expected remote verification failure message"
        );
        assert!(logs_contain_field("source", "remote"), "expected source=remote field");
        assert!(logs_contain_field("stage", "verification"), "expected stage=verification field");
        assert!(!logs_contain(secret), "logs must not contain API key material");
    }

    #[tokio::test]
    async fn verification_failures_do_not_surface_api_key_in_error_strings() {
        let secret = "super-secret-api-key";
        let server = httpmock::MockServer::start();

        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(NonZeroU64::new(1).expect("1 is non-zero"))
                .format(types::OutputFormat::Json)
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        server.get_current_key(|when, then| {
            when.zotero_api_key(secret).zotero_api_version(3);
            then.into_inner().status(401);
        });

        let driver = ZoteroDriver::new(&config_at(&server.base_url(), Some(secret)), TransportEnablement::all())
            .await
            .expect("driver should construct even when verification fails");

        let read_err = match driver.read_service() {
            Ok(_) => panic!("both verifications failed, no read backend expected"),
            Err(err) => err,
        };
        let write_err = match driver.write_service() {
            Ok(_) => panic!("no authenticated remote means no write backend"),
            Err(err) => err,
        };

        let read_msg = read_err.to_string();
        let write_msg = write_err.to_string();
        assert!(!read_msg.contains(secret));
        assert!(!write_msg.contains(secret));
    }
}
