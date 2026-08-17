//! Generic Zotero service shell shared by read and write workflows.
//!
//! `ZoteroService<TClient>` owns the shared substrate that is duplicated
//! across the historical read and write services: the typed transport client,
//! library identity, source labeling (`local-api` / `web-api`), generated
//! client access, and shared response/header/version helpers.
//!
//! Its methods are split by transport capability rather than one flat trait:
//! read methods are available only when `TClient` implements the internal
//! read-capable transport trait, and write methods only when it implements
//! the write-capable trait. Because local clients are read-only and remote
//! clients are read+write, this bound keeps write capability off local-only
//! clients at the type level (see the `zotero-library-driver` OpenSpec spec).
//!
//! # Note on dead code
//!
//! This generic service shell is introduced in Phase 1 and the existing read
//! and write services are migrated onto it in Phase 2. Until then it is
//! constructed by `ZoteroDriver` (also introduced in Phase 1) but not yet
//! exercised by the MCP server; `dead_code` is allowed module-wide with this
//! justification.
#![allow(dead_code)]

use crate::integrations::ZoteroConfig;
use crate::integrations::zotero_web::{self, types};
use crate::zotero_client::{RequestClass, Source};
use crate::zotero_driver::{ReadCapable, TransportClient, WriteCapable};
use crate::zotero_read_service::{ReadError, VersionedResponse};

/// A generic Zotero service backed by a typed transport client.
///
/// `TClient` is a [`LocalClient<Validated>`][crate::zotero_driver::LocalClient]
/// or [`RemoteClient<Authenticated>`][crate::zotero_driver::RemoteClient],
/// whose capability traits bound which methods are visible on this instance.
#[derive(Clone)]
pub(crate) struct ZoteroService<TClient> {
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
    /// Constructs a service shell for the given client and active library
    /// identity, sourced from a [`ZoteroConfig`].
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
        let library_version = crate::integrations::extract_version(rv.headers());
        let total_results = crate::integrations::extract_total_results(rv.headers());
        let data = rv.into_inner();
        VersionedResponse {
            data,
            library_version,
            total_results,
        }
    }
}

impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient,
{
    /// The shared execution-gateway client for this service's transport.
    fn gateway(&self) -> &crate::zotero_client::Client {
        self.client.inner()
    }

    /// The transport source (local or remote) backing this service.
    pub(crate) fn source(&self) -> Source {
        self.client.inner().source()
    }

    /// The `context.source` label for this service's backend.
    pub(crate) fn source_label(&self) -> &'static str {
        match self.source() {
            Source::Local => "local-api",
            Source::Remote => "web-api",
        }
    }

    /// Returns the API key, or an empty string when the transport needs none
    /// (the local API ignores the key header).
    fn api_key_or_empty(&self) -> &str {
        self.api_key.as_deref().unwrap_or("")
    }
}

/// Read methods are available only for read-capable transports.
impl<TClient> ZoteroService<TClient>
where
    TClient: ReadCapable,
{
    /// Retrieves a single item by key.
    ///
    /// Routes through the shared execution gateway with a rebuildable request
    /// factory; every attempt reconstructs the generated request. This is the
    /// generic read-method surface the read tools rely on (introduced in
    /// Phase 1; the full read repertory is migrated in Phase 2).
    pub(crate) async fn get_item(&self, item_key: &str) -> Result<VersionedResponse<types::Item>, ReadError> {
        let lt = crate::integrations::parse_library_type::<types::GetItemLibraryType>(&self.library_type)
            .map_err(crate::integrations::ZoteroApiError::Config)?;
        let ik: types::GetItemItemKey = item_key
            .try_into()
            .map_err(|_| crate::integrations::ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;
        let library_id = self.library_id;
        let api_key = self.api_key_or_empty().to_owned();
        let gateway = self.gateway();
        let sdk = gateway.sdk().clone();
        let rv = gateway
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let lt = lt;
                let ik = ik.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.get_item()
                        .library_type(lt)
                        .library_id(library_id)
                        .item_key(ik)
                        .zotero_api_version(3)
                        .zotero_api_key(api_key)
                        .send()
                        .await
                }
            })
            .await
            .map_err(crate::zotero_read_service::map_progenitor_error)?;
        Ok(Self::versioned(rv))
    }
}

/// Write methods are available only for write-capable transports.
///
/// Introduced as the write-method surface in Phase 1; the full write repertory
/// is migrated in Phase 2.
impl<TClient> ZoteroService<TClient> where TClient: WriteCapable {}
