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
//!
//! # Note on dead code
//!
//! This module is introduced in Phase 1 of the refactor and is wired into the
//! MCP server and service layer in later phases (tasks 2.x/3.x). Until then its
//! items are intentionally not referenced; `dead_code` is allowed module-wide
//! with this justification rather than suppressing each item individually.
#![allow(dead_code)]

use std::marker::PhantomData;

use crate::integrations::{ZoteroConfig, extract_version, zotero_web};
use crate::mcp_server::{AttachmentSelectionMode, FulltextMode, ItemBundle};
use crate::zotero_client::{Client, ClientPolicies, RequestClass, Source};
use crate::zotero_read_service::{ReadError, VersionedResponse};
use crate::zotero_service::{CollectionListParams, SearchParams, TagListParams, ZoteroService};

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
        self.inner().source()
    }
}

/// Typed local transport wrapper. Only `Validated` states are usable.
#[derive(Clone)]
pub struct LocalClient<State = Validated> {
    inner: Client,
    _state: PhantomData<State>,
}

/// An un-validated local client (constructed but not yet health-checked).
pub type LocalClientUnvalidated = LocalClient<()>;

impl LocalClient<()> {
    /// Runs the local library-version health check and, on success, returns a
    /// validated [`LocalClient`].
    ///
    /// The check succeeds only when `GET /{library_type}/{library_id}/items/top
    /// ?limit=1&format=versions` against the local API returns HTTP 200 with a
    /// parseable `Last-Modified-Version` header.
    pub async fn validate(self, library_type: &str, library_id: i64) -> Result<LocalClient<Validated>, ReadError> {
        let lt = crate::integrations::parse_library_type::<zotero_web::types::ListTopItemsLibraryType>(library_type)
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
                        .format(zotero_web::types::ListTopItemsFormat::Versions)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero_read_service::map_progenitor_error)?;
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

impl LocalClient<Validated> {
    /// Wraps an existing gateway as validated WITHOUT running the network
    /// health check.
    ///
    /// # Transitional — do not use for production driver construction
    ///
    /// This exists ONLY so the legacy synchronous `ZoteroReadService` wrapper
    /// keeps compiling and testing during Phase 2, before the MCP server is
    /// rewired to the driver. It **bypasses the OpenSpec verification
    /// invariant** that only clients that passed the local health check are
    /// `Validated`. The `ZoteroDriver` uses the verifying async
    /// [`validate`](Self::validate) path and MUST NOT use this constructor; it
    /// must be removed once the legacy wrapper is retired in Phase 3.
    pub(crate) fn presumed_validated(inner: Client) -> Self {
        Self {
            inner,
            _state: PhantomData,
        }
    }
}

impl TransportClient for LocalClient<()> {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
impl ReadCapable for LocalClient<Validated> {}

/// Typed remote transport wrapper. Only `Authenticated` states are usable.
#[derive(Clone)]
pub struct RemoteClient<State = Authenticated> {
    inner: Client,
    _state: PhantomData<State>,
}

/// An un-authenticated remote client (constructed but not yet verified).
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
            .map_err(crate::zotero_read_service::map_progenitor_error)?;

        // 2) Prove access to the configured library via its versions request.
        let lt = crate::integrations::parse_library_type::<zotero_web::types::ListTopItemsLibraryType>(library_type)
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
                        .format(zotero_web::types::ListTopItemsFormat::Versions)
                        .zotero_api_version(3)
                        .zotero_api_key(api_key)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero_read_service::map_progenitor_error)?;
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

impl RemoteClient<Authenticated> {
    /// Wraps an existing gateway as authenticated WITHOUT running the network
    /// checks.
    ///
    /// # Transitional — do not use for production driver construction
    ///
    /// This exists ONLY so the legacy synchronous `ZoteroWriteService` wrapper
    /// keeps compiling and testing during Phase 2, before the MCP server is
    /// rewired to the driver. It **bypasses the OpenSpec verification
    /// invariant** (it does not run `GET /keys/current` nor the library
    /// versions check). The `ZoteroDriver` uses the verifying async
    /// [`authenticate`](Self::authenticate) path and MUST NOT use this
    /// constructor; it must be removed once the legacy wrapper is retired in
    /// Phase 3.
    pub(crate) fn presumed_authenticated(inner: Client) -> Self {
        Self {
            inner,
            _state: PhantomData,
        }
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
pub(crate) fn build_client(source: Source, base_url: &str, policies: &ClientPolicies) -> Client {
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
#[derive(Debug, Clone)]
pub struct LibraryIdentity {
    /// Library type: `"users"` or `"groups"`.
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
    pub(crate) const fn source_label(&self) -> &'static str {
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
    ) -> Result<VersionedResponse<zotero_web::types::Item>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_item(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item(item_key).await,
        }
    }

    pub(crate) async fn get_items(
        &self,
        item_keys: &[String],
    ) -> Result<(Vec<zotero_web::types::Item>, Vec<crate::mcp_server::PartialFailure>, Option<i64>), ReadError> {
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
    ) -> Result<(Vec<ItemBundle>, Vec<crate::mcp_server::PartialFailure>, Vec<String>, Option<i64>), ReadError> {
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

    pub(crate) async fn get_item_children(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_item_children(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item_children(item_key).await,
        }
    }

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
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.search_items_advanced(params).await,
            SelectedReadService::Remote(svc) => svc.search_items_advanced(params).await,
        }
    }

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
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Collection>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.list_collections_paged(params).await,
            SelectedReadService::Remote(svc) => svc.list_collections_paged(params).await,
        }
    }

    pub(crate) async fn get_collection_items(
        &self,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_collection_items(collection_key).await,
            SelectedReadService::Remote(svc) => svc.get_collection_items(collection_key).await,
        }
    }

    pub(crate) async fn list_tags(&self) -> Result<VersionedResponse<Vec<zotero_web::types::Tag>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.list_tags().await,
            SelectedReadService::Remote(svc) => svc.list_tags().await,
        }
    }

    pub(crate) async fn list_tags_paged(
        &self,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Tag>>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.list_tags_paged(params).await,
            SelectedReadService::Remote(svc) => svc.list_tags_paged(params).await,
        }
    }

    pub(crate) async fn get_item_fulltext(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<zotero_web::types::FulltextContent>, ReadError> {
        match self {
            SelectedReadService::Local(svc) => svc.get_item_fulltext(item_key).await,
            SelectedReadService::Remote(svc) => svc.get_item_fulltext(item_key).await,
        }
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
    /// Retained non-secret interaction configuration and library identity for
    /// this driver (the single source of library context).
    context: DriverContext,
    /// The transport enablement the driver was constructed with.
    enablement: TransportEnablement,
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
    pub local_base_url: String,
    /// Web API base URL.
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
    pub(crate) async fn new_with_policies(
        config: &ZoteroConfig,
        enablement: TransportEnablement,
        policies: &ClientPolicies,
    ) -> Result<Self, DriverError> {
        let library_id = crate::zotero_read_service::parse_library_id(&config.library_id)
            .map_err(|e| DriverError::Config(e.to_string()))?;
        let context = DriverContext {
            local_base_url: config.local_base_url.clone(),
            web_base_url: config.web_base_url.clone(),
            library_type: config.library_type.clone(),
            library_id: config.library_id.clone(),
        };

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
                    local = Some(ZoteroService::new(validated, config, library_id));
                }
                Err(e) => {
                    tracing::error!(
                        source = "local",
                        stage = "validation",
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
                        remote = Some(ZoteroService::new(authenticated, config, library_id));
                    }
                    Err(e) => {
                        tracing::warn!(
                            source = "remote",
                            stage = "verification",
                            error = %e,
                            "remote Zotero transport verification failed"
                        );
                    }
                }
            } else {
                tracing::warn!(source = "remote", "remote Zotero transport disabled: no API key configured");
            }
        }

        Ok(Self {
            local,
            remote,
            context,
            enablement,
        })
    }

    /// Returns the retained non-secret interaction configuration.
    pub fn context(&self) -> &DriverContext {
        &self.context
    }

    /// Returns the transport enablement this driver was constructed with.
    pub fn enablement(&self) -> &TransportEnablement {
        &self.enablement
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

    /// Returns the remote write-capable service.
    ///
    /// Local availability never changes write routing; writes are remote-only.
    pub fn write_service(&self) -> Result<&ZoteroService<RemoteClient<Authenticated>>, DriverError> {
        self.remote.as_ref().ok_or(DriverError::NoWriteBackend)
    }
}
