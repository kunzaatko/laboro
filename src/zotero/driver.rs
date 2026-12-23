//! Shared Zotero interaction driver and verified transport clients.
//!
//! This module owns the `ZoteroDriver` (sole owner of Zotero interaction
//! configuration, verified typed clients, and read/write service selection),
//! the typed client wrappers (`LocalClient`, `RemoteClient`) whose only
//! constructors run the health check / authentication, and the
//! transport-capability marker traits that bound service method surfaces
//! (see the `zotero-library-driver` OpenSpec spec).
//!
//! Only verified clients exist and are used to construct read- or
//! write-capable services. A disabled transport is never
//! constructed, health-checked, selected, or used as a fallback path.

use std::fmt;
use std::num::NonZeroU64;

use crate::zotero::client::{Client, ClientPolicies, RequestClass, Source};
use crate::zotero::contracts::{FulltextMode, ItemBundle};
use crate::zotero::contracts::{ReadError, VersionedResponse, WriteError, WriteOutcome, WriteResult};
use crate::zotero::contracts::{SearchParams, TagListParams};
use crate::zotero::generated::zotero_web;
use crate::zotero::indexing_service::{AttachmentMetadataResolution, IndexingSourceError, ParentKeyResolution};
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, LibraryType, ResolvedAttachmentMetadata, ResolvedAttachmentTarget,
    ResolvedParentItem, SourceOutcome,
};
use crate::zotero::service::ZoteroService;
use crate::zotero::{config::ZoteroConfig, transport::extract_version};

/// Read-capable transport. Implemented for validated local and authenticated
/// remote clients.
pub trait ReadCapable: TransportClient {}
/// Write-capable transport. Implemented for authenticated remote clients and local write
/// sessions ([`crate::zotero::local_write::LocalWriteClient`]).
pub trait WriteCapable: TransportClient {}

/// A typed transport client exposing the shared execution-gateway `Client`.
pub trait TransportClient {
    /// Returns the shared execution-gateway client.
    fn inner(&self) -> &Client;
    /// The transport source (local or remote).
    fn source(&self) -> Source {
        self.inner().source
    }
    /// The key of a local write session, which the service sends and renews after a 401; `None`
    /// for every other transport.
    fn local_auth(&self) -> Option<&crate::zotero::local_write::LocalAuth> {
        None
    }
}

/// Where writes go (`[zotero].write_backend`, overridden by `--write-backend`; `design.md` D2 and
/// D7 of `local-first-writes`). Only the user chooses it, never an MCP tool call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WriteBackend {
    /// The local API when it is reachable, write-capable and authorised, else the web API.
    #[default]
    Auto,
    /// The local API only; writes fail when it cannot take them.
    Local,
    /// The web API only.
    Web,
}

impl WriteBackend {
    /// The accepted values, as the command line lists them.
    pub(crate) const NAMES: [&'static str; 3] = ["auto", "local", "web"];
}

impl std::str::FromStr for WriteBackend {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "local" => Ok(Self::Local),
            "web" => Ok(Self::Web),
            other => Err(format!("unknown write backend {other:?} (auto, local or web)")),
        }
    }
}

impl fmt::Display for WriteBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Auto => "auto",
            Self::Local => "local",
            Self::Web => "web",
        })
    }
}

/// Local transport wrapper. Its only non-test constructor is [`LocalClient::validate`], so a
/// `LocalClient` always passed the local health check.
#[derive(Clone)]
pub struct LocalClient {
    inner: Client,
    /// The `Zotero-Server-ID` of the health check (Zotero 10 sends one): the instance whose
    /// versions the reads saw.
    server_id: Option<String>,
}

impl LocalClient {
    /// Runs the local library-version health check on `inner` and, on success, returns a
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
    pub async fn validate(inner: Client, library_type: LibraryType, library_id: i64) -> Result<Self, ReadError> {
        let lt = zotero_web::types::LibraryType::from(library_type);
        let sdk = inner.sdk().clone();
        let rv = inner
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.list_top_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .limit(NonZeroU64::MIN)
                        .format(zotero_web::types::OutputFormat::Json)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero::contracts::map_progenitor_error)?;
        if extract_version(rv.headers()).is_none() {
            return Err(crate::zotero::transport::ZoteroApiError::Config(
                "local health check: missing or unparseable Last-Modified-Version header".into(),
            )
            .into());
        }
        Ok(Self {
            inner,
            server_id: crate::zotero::transport::server_id_from(rv.headers()),
        })
    }

    /// Wraps an already-built shared gateway client for test-only cross-service wiring.
    #[cfg(test)]
    pub(crate) fn from_shared_client_for_tests(inner: Client) -> Self {
        Self {
            inner,
            server_id: None,
        }
    }
}

impl TransportClient for LocalClient {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
impl ReadCapable for LocalClient {}

/// Remote transport wrapper. Its only non-test constructor is [`RemoteClient::authenticate`], so
/// a `RemoteClient` always has a valid API key and verified library access.
#[derive(Clone)]
pub struct RemoteClient {
    inner: Client,
}

impl RemoteClient {
    /// Validates the API key and configured-library access on `inner` and, on success,
    /// returns an authenticated [`RemoteClient`].
    ///
    /// Requires both `GET /keys/current` to return HTTP 200 (proving key
    /// validity) and the configured-library versions request to return HTTP
    /// 200 with a parseable `Last-Modified-Version` header (proving library
    /// access). A remote transport without an API key fails authentication.
    pub async fn authenticate(
        inner: Client,
        api_key: &str,
        library_type: LibraryType,
        library_id: i64,
    ) -> Result<Self, ReadError> {
        // 1) Prove the key is valid via /keys/current.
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
        let lt = zotero_web::types::LibraryType::from(library_type);
        let sdk = inner.sdk().clone();
        let rv = inner
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let api_key = api_key.to_owned();
                async move {
                    sdk.list_top_items()
                        .library_type(lt)
                        .library_id(library_id)
                        .limit(NonZeroU64::MIN)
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
            return Err(crate::zotero::transport::ZoteroApiError::Config(
                "remote verification: missing or unparseable Last-Modified-Version header".into(),
            )
            .into());
        }
        Ok(Self {
            inner,
        })
    }

    /// Wraps an already-built shared gateway client for test-only cross-service wiring.
    #[cfg(test)]
    pub(crate) fn from_shared_client_for_tests(inner: Client) -> Self {
        Self {
            inner,
        }
    }
}

impl TransportClient for RemoteClient {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
// Authenticated remote clients support both reads (remote read fallback) and
// writes; the driver retains them for both service surfaces.
impl ReadCapable for RemoteClient {}
impl WriteCapable for RemoteClient {}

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

/// The web API client, sending the API key with every request: reads need it as much as writes
/// on a private library. The header is marked sensitive, so it never appears in debug output.
fn web_client(base_url: &str, policies: &ClientPolicies, api_key: &str) -> Client {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(mut value) = reqwest::header::HeaderValue::from_str(api_key) {
        value.set_sensitive(true);
        headers.insert("Zotero-API-Key", value);
    }
    Client::with_headers(Source::Remote, base_url, &policies.remote, headers, crate::zotero::client::REQUEST_TIMEOUT)
}

/// `GET {base}schema` through the shared execution gateway (raw: the schema is not in the OpenAPI document).
async fn fetch_schema_from(client: &Client) -> Result<Vec<u8>, crate::zotero::transport::ZoteroApiError> {
    use crate::zotero::transport::ZoteroApiError;
    let url = format!("{}/schema", client.sdk().baseurl.trim_end_matches('/'));
    let http = client.sdk().client.clone();
    let response = client
        .execute_raw(RequestClass::get(), || {
            let (http, url) = (http.clone(), url.clone());
            async move { http.get(url).header("Zotero-API-Version", "3").send().await }
        })
        .await?;
    let status = response.status();
    if !status.is_success() {
        return Err(ZoteroApiError::Api {
            status: status.as_u16(),
            message: format!("GET {url} failed"),
        });
    }
    Ok(response.bytes().await?.to_vec())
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
    /// No backend can take the writes; the message says why.
    #[error("no usable Zotero write backend: {0}")]
    NoWriteBackend(String),
    /// The local API was selected for the writes and refused them (the user denied access, the
    /// prompt failed, or `write_backend = "local"` and it cannot write); nothing was written and
    /// the web API is not used instead.
    #[error(transparent)]
    LocalWrites(#[from] crate::zotero::local_write::LocalWriteError),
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
/// `ZoteroService<LocalClient>` or `ZoteroService<RemoteClient>`
/// from a single method without an enum facade.
pub enum SelectedReadService<'a> {
    /// A local-API-backed read service.
    Local(&'a ZoteroService<LocalClient>),
    /// A web-API-backed read service (fallback).
    Remote(&'a ZoteroService<RemoteClient>),
}

/// Runs `$body` with `$service` bound to the selected read backend.
macro_rules! on_read {
    ($selected:expr, $service:ident => $body:expr) => {
        match $selected {
            SelectedReadService::Local($service) => $body,
            SelectedReadService::Remote($service) => $body,
        }
    };
}

impl<'a> SelectedReadService<'a> {
    /// The `context.source` label for the selected backend.
    pub const fn source_label(&self) -> &'static str {
        match self {
            SelectedReadService::Local(_) => "local-api",
            SelectedReadService::Remote(_) => "web-api",
        }
    }

    /// Reads one item.
    pub(crate) async fn get_item(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<crate::zotero::contracts::Item>, ReadError> {
        Ok(on_read!(self, svc => svc.get_item(item_key).await)?.map(Into::into))
    }

    pub(crate) async fn get_items_with_expansions(
        &self,
        item_keys: &[String],
        include_notes: bool,
        include_attachments: bool,
        fulltext_mode: FulltextMode,
    ) -> Result<(Vec<ItemBundle>, Vec<crate::zotero::contracts::PartialFailure>, Vec<String>, Option<i64>), ReadError>
    {
        on_read!(self, svc => {
            svc.get_items_with_expansions(item_keys, include_notes, include_attachments, fulltext_mode).await
        })
    }

    #[cfg(test)]
    pub(crate) async fn search_items(
        &self,
        query: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        on_read!(self, svc => svc.search_items(query).await)
    }

    /// The attachment children of `item_key`.
    pub(crate) async fn attachment_children(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<Vec<zotero_web::types::Item>>, ReadError> {
        on_read!(self, svc => svc.get_item_children_filtered(item_key, Some("attachment")).await)
    }

    pub(crate) async fn search_items_advanced(
        &self,
        params: &SearchParams<'_>,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Item>>, ReadError> {
        let resp = on_read!(self, svc => svc.search_items_advanced(params).await)?;
        Ok(resp.map(|items| items.into_iter().map(Into::into).collect()))
    }

    /// Every collection of the library, read page by page; trashed ones only with
    /// `include_trashed`.
    pub(crate) async fn list_all_collections(
        &self,
        include_trashed: bool,
    ) -> Result<Vec<crate::zotero::contracts::Collection>, ReadError> {
        let collections = on_read!(self, svc => svc.list_all_collections(include_trashed).await).map_err(read_error)?;
        Ok(collections.into_iter().map(Into::into).collect())
    }

    /// The items of `keys` the library holds (not trashed), read in batches with `itemKey`.
    pub(crate) async fn items_by_key(
        &self,
        keys: &[String],
    ) -> Result<std::collections::HashMap<String, crate::zotero::contracts::Item>, ReadError> {
        let items = on_read!(self, svc => svc.items_by_key(keys).await).map_err(read_error)?;
        Ok(items.into_iter().map(|(key, item)| (key, item.into())).collect())
    }

    pub(crate) async fn list_tags_paged(
        &self,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Tag>>, ReadError> {
        let resp = on_read!(self, svc => svc.list_tags_paged(params).await)?;
        Ok(resp.map(|tags| tags.into_iter().map(Into::into).collect()))
    }

    /// One page of the tags of the items in a collection.
    pub(crate) async fn collection_item_tags(
        &self,
        collection_key: &str,
        limit: Option<usize>,
        start: u64,
    ) -> Result<VersionedResponse<Vec<crate::zotero::contracts::Tag>>, ReadError> {
        let resp = on_read!(self, svc => svc.list_collection_item_tags(collection_key, limit, start).await)?;
        Ok(resp.map(|tags| tags.into_iter().map(Into::into).collect()))
    }

    pub(crate) async fn get_item_fulltext(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<crate::zotero::contracts::FulltextContent>, ReadError> {
        Ok(on_read!(self, svc => svc.get_item_fulltext(item_key).await)?.map(Into::into))
    }
}

/// A listing failure as a read error.
fn read_error(error: IndexingSourceError) -> ReadError {
    match error {
        IndexingSourceError::Read(error) => error,
        IndexingSourceError::Api(error) => ReadError(error),
        other => ReadError(crate::zotero::transport::ZoteroApiError::Config(other.to_string())),
    }
}

/// The service an operation writes through, selected once before its first write.
enum WriteTarget<'a> {
    /// A local write session (or, for a dry run, its keyless preview).
    Local(ZoteroService<crate::zotero::local_write::LocalWriteClient>),
    /// The authenticated web API service.
    Remote(&'a ZoteroService<RemoteClient>),
}

/// Runs `$body` with `$service` bound to whichever backend was selected.
macro_rules! on_target {
    ($selected:expr, $service:ident => $body:expr) => {
        match &$selected.target {
            WriteTarget::Local($service) => $body,
            WriteTarget::Remote($service) => $body,
        }
    };
}

/// A selected write service: the local API or the web API, chosen once per operation before its
/// first write (`design.md` D1 and D2 of `local-first-writes`). Every write of the operation goes
/// through it; it never switches backend and never retries a failed write through the other one.
pub struct SelectedWriteService<'a> {
    target: WriteTarget<'a>,
    /// Why the writes go to the web API although a local API runs, for the result's warnings.
    note: Option<String>,
}

impl<'a> SelectedWriteService<'a> {
    /// The `context.source` label of the backend written to.
    pub const fn source_label(&self) -> &'static str {
        match self.target {
            WriteTarget::Local(_) => "local-api",
            WriteTarget::Remote(_) => "web-api",
        }
    }

    /// Why the writes go to the web API although a local API runs (`None` otherwise).
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// The library written to, for messages (`web-api library users/12345`).
    pub(crate) fn library(&self) -> String {
        let (library_type, library_id) = on_target!(self, service => (service.library_type, service.library_id));
        format!("{} library {library_type}/{library_id}", self.source_label())
    }

    /// Executes a batch of item operations.
    pub async fn execute_item_operations(
        &self,
        operations: &[crate::zotero::contracts::ItemOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        on_target!(self, service => service.execute_item_operations(operations, options).await)
    }

    /// Executes a batch of collection operations.
    pub async fn execute_collection_operations(
        &self,
        operations: &[crate::zotero::contracts::CollectionOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        on_target!(self, service => service.execute_collection_operations(operations, options).await)
    }

    /// Executes a batch of attachment operations.
    pub async fn execute_attachment_operations(
        &self,
        operations: &[crate::zotero::contracts::AttachmentOperation],
        options: &crate::zotero::contracts::WriteOptions,
    ) -> Vec<WriteOutcome> {
        on_target!(self, service => service.execute_attachment_operations(operations, options).await)
    }

    /// Patches an item.
    pub async fn patch_item(
        &self,
        item_key: &str,
        version: i64,
        patch: zotero_web::types::ItemPatch,
    ) -> Result<WriteResult, WriteError> {
        on_target!(self, service => service.patch_item(item_key, version, patch).await)
    }

    /// Creates a new item.
    pub async fn create_item(
        &self,
        item: zotero_web::types::ItemData,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        on_target!(self, service => service.create_item(item, library_version).await)
    }

    /// Creates an attachment item ([`ZoteroService::create_attachment`]).
    pub(crate) async fn create_attachment(
        &self,
        attachment: zotero_web::types::ItemData,
    ) -> Result<WriteResult, WriteError> {
        on_target!(self, service => service.create_attachment(attachment, None).await)
    }

    /// Creates 1 to 50 items in one request; one result per item, in order.
    pub(crate) async fn create_items(
        &self,
        items: Vec<zotero_web::types::ItemData>,
        library_version: Option<i64>,
    ) -> Result<Vec<Result<WriteResult, WriteError>>, WriteError> {
        on_target!(self, service => service.create_items(items, library_version).await)
    }

    /// Deletes an item.
    pub async fn delete_item(&self, item_key: &str, version: i64) -> Result<WriteResult, WriteError> {
        on_target!(self, service => service.delete_item(item_key, version).await)
    }

    /// Creates a note item.
    pub async fn create_note(
        &self,
        parent_item_key: &str,
        note_html: &str,
        library_version: Option<i64>,
    ) -> Result<WriteResult, WriteError> {
        on_target!(self, service => service.create_note(parent_item_key, note_html, library_version).await)
    }

    /// Reads an item from the backend written to (its versions are the ones that backend checks).
    pub(crate) async fn get_item(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<zotero_web::types::Item>, ReadError> {
        on_target!(self, service => service.get_item(item_key).await)
    }

    /// Uploads the file of a new (fileless) stored attachment; returns the version after it.
    pub(crate) async fn upload_new_file(
        &self,
        attachment_key: &str,
        filename: &str,
        file_data: &[u8],
    ) -> Result<Option<i64>, WriteError> {
        on_target!(self, service => service.upload_new_file(attachment_key, filename, file_data, None).await)
    }
}

/// Sole owner of Zotero interaction configuration, verified typed clients, and
/// read/write service selection.
///
/// `ZoteroDriver` owns the active configuration-derived interaction state,
/// constructs and caches only verified typed clients (`LocalClient`
/// / `RemoteClient`) that are valid for the active
/// configuration, retains the active library identity, and exposes
/// `read_service()` / `write_service()` selection used by the MCP layer and
/// future Zotero-backed tool modules.
#[derive(Clone)]
pub struct ZoteroDriver {
    /// Validated local read service, when the local transport is enabled and
    /// health-checked.
    local: Option<ZoteroService<LocalClient>>,
    /// Authenticated remote service, when the remote transport is enabled and
    /// verified. Serves both read fallback and writes.
    remote: Option<ZoteroService<RemoteClient>>,
    /// The configured library (the single source of library context).
    library: crate::zotero::indexing_source::LibraryIdentity,
    /// The transport enablement the driver was constructed with.
    enablement: TransportEnablement,
    /// Where local write keys live, when the caller allows local writes.
    local_keys: Option<crate::zotero::local_write::LocalKeyStore>,
    /// Where writes go (`[zotero].write_backend` or `--write-backend`).
    write_backend: WriteBackend,
    /// Whether a local write may show Zotero's authorization prompt (the live tests never do).
    local_prompt: bool,
    /// Where listings are remembered for shell completion, when the caller keeps a map.
    library_map: Option<crate::zotero::library_map::LibraryMap>,
}

// Not derived: it shows which transports are available, not the services and key store.
impl fmt::Debug for ZoteroDriver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ZoteroDriver")
            .field("library", &self.library)
            .field("local_read_available", &self.local.is_some())
            .field("web_read_available", &self.remote.is_some())
            .field("enablement", &self.enablement)
            .field("write_backend", &self.write_backend)
            .finish()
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
        let library = config.library;
        let library_type = library.library_type;
        let library_id = i64::try_from(library.library_id)
            .map_err(|error| DriverError::Config(format!("library ID exceeds the supported range: {error}")))?;
        // Structured fields attached to every verification log so the startup
        // state is debuggable in context. The API key is never logged verbatim;
        // only its cloaked form (first 3 chars) may appear, and only in the
        // summary, never in per-backend failure logs.
        let scope = (tracing::field::display(&library.library_type), tracing::field::display(&library.library_id));

        let mut local = None;
        let mut remote = None;

        // Local transport: validate if enabled.
        if enablement.local {
            let inner = build_client(Source::Local, config.local_sdk_base(), policies);
            match LocalClient::validate(inner, library_type, library_id).await {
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
                let inner = web_client(config.web_sdk_base(), policies, api_key);
                match RemoteClient::authenticate(inner, api_key, library_type, library_id).await {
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
            api_key = %crate::zotero::transport::cloak_secret(config.api_key()),
            local = local_state,
            remote = remote_state,
            read = local_state || remote_state,
            web_write = remote_state,
            "Zotero backend verification complete"
        );

        Ok(Self {
            local,
            remote,
            library,
            enablement,
            local_keys: None,
            write_backend: WriteBackend::Auto,
            local_prompt: true,
            library_map: None,
        })
    }

    /// The active library identity in its serialized tool-result `context` form.
    pub fn library_identity(&self) -> LibraryIdentity {
        LibraryIdentity {
            library_type: self.library.library_type.to_string(),
            id: self.library.library_id.to_string(),
        }
    }

    /// The configured Zotero library.
    pub(crate) fn library(&self) -> crate::zotero::indexing_source::LibraryIdentity {
        self.library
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

    /// Fetches the raw Zotero schema JSON (`GET {base}schema`, which is public): from the local API
    /// first, then from the web API when the local one is unavailable or fails.
    pub(crate) async fn fetch_schema(&self) -> Result<Vec<u8>, ReadError> {
        let mut last =
            ReadError(crate::zotero::transport::ZoteroApiError::Config("no usable Zotero read backend".to_owned()));
        let clients = [self.local.as_ref().map(|service| service.gateway()), self.remote.as_ref().map(|s| s.gateway())];
        for client in clients.into_iter().flatten() {
            match fetch_schema_from(client).await {
                Ok(bytes) => return Ok(bytes),
                Err(error) => last = ReadError(error),
            }
        }
        Err(last)
    }

    /// Allows writes through the local API, keeping persistent local API keys in `keys`. Without
    /// it, writes go to the web API (and `write_backend = "local"` fails).
    pub(crate) fn with_local_writes(mut self, keys: crate::zotero::local_write::LocalKeyStore) -> Self {
        self.local_keys = Some(keys);
        self
    }

    /// Sets where writes go (the command-line flag, else `[zotero].write_backend`).
    pub(crate) fn with_write_backend(mut self, backend: WriteBackend) -> Self {
        self.write_backend = backend;
        self
    }

    /// Never shows Zotero's authorization prompt: a local write without a stored, valid key fails.
    /// The live write tests use it, so a test run never asks the user anything.
    #[cfg(feature = "test-support")]
    pub(crate) fn without_local_prompt(mut self) -> Self {
        self.local_prompt = false;
        self
    }

    /// Remembers every listing of the library's items and collections in the library map under
    /// `cache_dir`, for shell completion.
    pub(crate) fn with_library_map(mut self, cache_dir: &std::path::Path) -> Self {
        self.library_map = Some(crate::zotero::library_map::LibraryMap::new(cache_dir, self.library));
        self
    }

    /// Records listed items in the library map; `whole` when the whole library was listed.
    async fn remember_items(&self, parents: &[ResolvedParentItem], whole: bool) {
        if let Some(map) = self.library_map.clone() {
            let listed = crate::zotero::library_map::Listed::of(parents);
            let _ = tokio::task::spawn_blocking(move || map.record_items(listed, whole)).await;
        }
    }

    /// Records listed tags (as the API returns them) in the library map.
    pub(crate) async fn remember_tags<T: serde::Serialize>(&self, listed: &[T]) {
        if let Some(map) = self.library_map.clone() {
            let tags: Vec<String> = listed
                .iter()
                .filter_map(|tag| serde_json::to_value(tag).ok()?.get("tag")?.as_str().map(str::to_owned))
                .collect();
            let _ = tokio::task::spawn_blocking(move || map.record_tags(tags)).await;
        }
    }

    /// Records every collection of the library, as listed, in the library map.
    pub(crate) async fn remember_collections<T: serde::Serialize>(&self, listed: &[T]) {
        if let Some(map) = self.library_map.clone() {
            let listed: Vec<serde_json::Value> =
                listed.iter().filter_map(|collection| serde_json::to_value(collection).ok()).collect();
            let _ = tokio::task::spawn_blocking(move || map.record_collections(&listed)).await;
        }
    }

    /// Why the local API cannot be tried for writes, before any request.
    fn local_unavailable(&self) -> Option<crate::zotero::local_write::LocalWriteError> {
        use crate::zotero::local_write::LocalWriteError;
        if self.local_keys.is_none() {
            Some(LocalWriteError::NotEnabled)
        } else if self.local.is_none() {
            Some(LocalWriteError::NoLocalApi)
        } else {
            None
        }
    }

    /// The web API write target, or why there is none.
    fn remote_target(&self, local: Option<&str>) -> Result<SelectedWriteService<'_>, DriverError> {
        match &self.remote {
            Some(remote) => Ok(SelectedWriteService {
                target: WriteTarget::Remote(remote),
                note: None,
            }),
            None => Err(DriverError::NoWriteBackend(match local {
                Some(local) => format!(
                    "the local API cannot take the writes ({local}) and the web API has no authenticated client \
                     (set the API key in the environment variable `[zotero].api_key_env` names)"
                ),
                None => "the web API was chosen for writes (`--write-backend web` or `[zotero].write_backend`), \
                         but it has no authenticated client (set the API key in the environment variable \
                         `[zotero].api_key_env` names)"
                    .to_owned(),
            })),
        }
    }

    /// Selects the write service of one operation, before its first write (`design.md` D1, D2):
    /// with `auto`, the local API when it is reachable, write-capable and authorised (asking Zotero
    /// for a key when none is stored, which waits for the user), else the authenticated web API;
    /// `local` and `web` use only that backend. A denied or failed authorisation is an error, never
    /// a reason to write through the web API.
    pub async fn write_service(&self) -> Result<SelectedWriteService<'_>, DriverError> {
        use crate::zotero::local_write::LocalWriteError;
        if self.write_backend == WriteBackend::Web {
            return self.remote_target(None);
        }
        let opened = match (self.local_unavailable(), &self.local, &self.local_keys) {
            (None, Some(local), Some(keys)) => {
                let expected = local.client.server_id.as_deref();
                crate::zotero::local_write::open(local, keys, expected, self.local_prompt).await
            }
            (reason, ..) => Err(reason.unwrap_or(LocalWriteError::NotEnabled)),
        };
        match opened {
            Ok(service) => Ok(SelectedWriteService {
                target: WriteTarget::Local(service),
                note: None,
            }),
            Err(reason) if self.write_backend == WriteBackend::Auto && reason.allows_web_fallback() => {
                let mut selected = self.remote_target(Some(&reason.to_string()))?;
                // Without local writes enabled or a local API there is nothing to explain.
                if !matches!(reason, LocalWriteError::NotEnabled | LocalWriteError::NoLocalApi) {
                    selected.note = Some(format!("writing through the web API: {reason}"));
                }
                Ok(selected)
            }
            Err(reason) => Err(DriverError::LocalWrites(reason)),
        }
    }

    /// The write service a dry run reports, chosen like [`Self::write_service`] but without a
    /// request: it never asks Zotero for a key. Its operations must not be executed (dry runs and
    /// the "would anything take the writes" check only).
    pub fn dry_run_write_service(&self) -> Result<SelectedWriteService<'_>, DriverError> {
        match (self.write_backend, self.local_unavailable(), &self.local) {
            (WriteBackend::Web, ..) => self.remote_target(None),
            (_, None, Some(local)) => Ok(SelectedWriteService {
                target: WriteTarget::Local(crate::zotero::local_write::preview(local)),
                note: None,
            }),
            (WriteBackend::Local, reason, _) => {
                Err(DriverError::LocalWrites(reason.unwrap_or(crate::zotero::local_write::LocalWriteError::NoLocalApi)))
            }
            (WriteBackend::Auto, reason, _) => self.remote_target(reason.map(|reason| reason.to_string()).as_deref()),
        }
    }

    /// `laboro zotero authorize`: requests and stores a local key for the running Zotero without
    /// writing, or with `forget` deletes the stored one.
    pub(crate) async fn authorize_local_writes(
        &self,
        forget: bool,
    ) -> Result<crate::zotero::local_write::Authorization, DriverError> {
        match (self.local_unavailable(), &self.local, &self.local_keys) {
            (None, Some(local), Some(keys)) => {
                Ok(crate::zotero::local_write::authorize_ahead(local, keys, forget).await?)
            }
            (reason, ..) => {
                Err(DriverError::LocalWrites(reason.unwrap_or(crate::zotero::local_write::LocalWriteError::NotEnabled)))
            }
        }
    }

    /// The local transport (with the server ID) and the stored key of the running Zotero, for the
    /// live write tests' fixtures; `None` without a stored key.
    #[cfg(feature = "test-support")]
    pub(crate) async fn local_fixture_access(&self) -> Option<(Client, String)> {
        crate::zotero::local_write::fixture_access(self.local.as_ref()?, self.local_keys.as_ref()?).await
    }

    /// Whether a local key is stored for the running Zotero (`None`: no local write API answers).
    #[cfg(feature = "test-support")]
    pub(crate) async fn local_key_stored(&self) -> Option<bool> {
        match (&self.local, &self.local_keys) {
            (Some(local), Some(keys)) => crate::zotero::local_write::key_stored(local, keys).await,
            _ => None,
        }
    }
}

/// Runs one indexing read local-first: on the local service, then on the remote one when the local
/// read fails in a way the web API may answer.
macro_rules! local_first {
    ($driver:expr, $service:ident => $read:expr) => {{
        let driver = $driver;
        if let Some($service) = &driver.local {
            let result = $read;
            match &result {
                Err(error) if driver.remote.is_some() && may_fall_back(error) => {}
                _ => return result,
            }
        }
        match &driver.remote {
            Some($service) => $read,
            None => Err(no_read_backend()),
        }
    }};
}

/// Indexing reads: what `semantic::{extract, sync}`, `item list` and the translation operations
/// need of Zotero (parents in scope, their PDF attachments, the file bytes).
impl ZoteroDriver {
    /// Resolves one parent by item key, citation key or exact title.
    pub(crate) async fn resolve_parent(
        &self,
        selector: &ItemSelector,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let parent = self.read_parent(selector).await?;
        self.remember_items(std::slice::from_ref(&parent), false).await;
        Ok(parent)
    }

    async fn read_parent(&self, selector: &ItemSelector) -> Result<ResolvedParentItem, IndexingSourceError> {
        local_first!(self, service => service.resolve_parent_item(selector).await)
    }

    /// Resolves parents by canonical item key in batches, in key order; each key carries its own
    /// result. Keys whose local read may fall back are read from the web API together.
    pub(crate) async fn resolve_parent_keys(
        &self,
        keys: &[String],
    ) -> Result<Vec<ParentKeyResolution>, IndexingSourceError> {
        let results = self.read_parent_keys(keys).await?;
        let parents: Vec<ResolvedParentItem> =
            results.iter().filter_map(|(_, result)| result.as_ref().ok().cloned()).collect();
        self.remember_items(&parents, false).await;
        Ok(results)
    }

    async fn read_parent_keys(&self, keys: &[String]) -> Result<Vec<ParentKeyResolution>, IndexingSourceError> {
        let mut results = match (&self.local, &self.remote) {
            (Some(local), remote) => match local.resolve_parent_keys(keys).await {
                Ok(results) => results,
                Err(error) if remote.is_some() && may_fall_back(&error) => return self.remote_parent_keys(keys).await,
                Err(error) => return Err(error),
            },
            (None, _) => return self.remote_parent_keys(keys).await,
        };
        let Some(remote) = &self.remote else {
            return Ok(results);
        };
        let retry: Vec<String> = results
            .iter()
            .filter(|(_, result)| result.as_ref().is_err_and(may_fall_back))
            .map(|(key, _)| key.clone())
            .collect();
        if retry.is_empty() {
            return Ok(results);
        }
        match remote.resolve_parent_keys(&retry).await {
            Ok(remote_results) => {
                let mut remote_results: std::collections::HashMap<_, _> = remote_results.into_iter().collect();
                for (key, result) in &mut results {
                    if let Some(remote_result) = remote_results.remove(key) {
                        *result = remote_result;
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "web fallback for item keys failed; keeping the local results"),
        }
        Ok(results)
    }

    async fn remote_parent_keys(&self, keys: &[String]) -> Result<Vec<ParentKeyResolution>, IndexingSourceError> {
        match &self.remote {
            Some(remote) => remote.resolve_parent_keys(keys).await,
            None => Err(no_read_backend()),
        }
    }

    /// Resolves every parent reachable from the collection with this key or unique name.
    pub(crate) async fn collection_parents(&self, name: &str) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let (parents, collections) = self.collection_listing(name).await?;
        self.remember_collections(&collections).await;
        self.remember_items(&parents, false).await;
        Ok(parents)
    }

    async fn collection_listing(
        &self,
        name: &str,
    ) -> Result<(Vec<ResolvedParentItem>, Vec<zotero_web::types::Collection>), IndexingSourceError> {
        local_first!(self, service => service.resolve_collection_listing(name).await)
    }

    /// Enumerates every top-level parent item of the library. With a library map, the collections
    /// are listed too, so completion knows them.
    pub(crate) async fn all_parents(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let parents = self.read_all_parents().await?;
        if self.library_map.is_some() {
            self.remember_items(&parents, true).await;
            match self.listed_collections().await {
                Ok(collections) => self.remember_collections(&collections).await,
                Err(error) => tracing::debug!(%error, "collections not listed for the library map"),
            }
        }
        Ok(parents)
    }

    async fn read_all_parents(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        local_first!(self, service => service.resolve_all_parent_items().await)
    }

    async fn listed_collections(&self) -> Result<Vec<zotero_web::types::Collection>, IndexingSourceError> {
        local_first!(self, service => service.list_all_collections(false).await)
    }

    /// Keys of the items in Zotero's trash, including the children of trashed parents.
    pub(crate) async fn trashed_keys(&self) -> Result<std::collections::BTreeSet<String>, IndexingSourceError> {
        local_first!(self, service => service.trashed_keys().await)
    }

    /// Reads the metadata of every attachment child without resolving or downloading its bytes.
    pub(crate) async fn attachment_metadata(
        &self,
        parent: &ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError> {
        local_first!(self, service => service.resolve_attachment_metadata(self.library, parent).await)
    }

    /// Resolves a metadata record into a local path or a deferred web download. No bytes are
    /// fetched.
    pub(crate) async fn resolve_attachment_bytes(
        &self,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
        if metadata.freshness.library != self.library {
            return Err(IndexingSourceError::Decode(
                "attachment metadata does not belong to this configured library".to_owned(),
            ));
        }
        let web_eligible = matches!(metadata.link_mode(), Some("imported_file" | "imported_url"));
        if let Some(local) = &self.local {
            match local.resolve_attachment_bytes(metadata).await {
                Ok(target) => return Ok(target),
                Err(error) if web_eligible && self.remote.is_some() && may_fall_back(&error) => {}
                Err(error) => return Err(error),
            }
        }
        match &self.remote {
            Some(remote) if web_eligible => remote.resolve_attachment_bytes(metadata).await,
            _ => Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::NotConfigured,
            }),
        }
    }

    /// Opens the web download of a target resolved to [`AttachmentSource::WebBinary`].
    pub(crate) async fn open_web_stream(
        &self,
        target: &ResolvedAttachmentTarget,
    ) -> Result<futures::stream::BoxStream<'static, Result<bytes::Bytes, std::io::Error>>, SourceOutcome> {
        let valid = target.source == AttachmentSource::WebBinary
            && target.freshness.library == self.library
            && matches!(target.link_mode.as_deref(), Some("imported_file" | "imported_url"));
        if !valid {
            return Err(SourceOutcome::IncompatibleAttachment {
                reason: "Web stream descriptor does not match an eligible stored attachment".to_owned(),
            });
        }
        match &self.remote {
            Some(remote) => remote.open_web_binary_stream(&target.freshness.attachment_key).await,
            None => Err(SourceOutcome::NotConfigured),
        }
    }
}

fn no_read_backend() -> IndexingSourceError {
    IndexingSourceError::Api(crate::zotero::transport::ZoteroApiError::Config(
        "no usable Zotero indexing read backend".to_owned(),
    ))
}

/// Whether a failed local indexing read may be answered by the web API.
fn may_fall_back(error: &IndexingSourceError) -> bool {
    use crate::zotero::transport::ZoteroApiError;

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
        IndexingSourceError::SourceUnavailable {
            outcome,
        } => matches!(
            outcome,
            SourceOutcome::RetryablyUnavailable { .. }
                | SourceOutcome::MissingBytes { .. }
                | SourceOutcome::NotConfigured
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
