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
//! ## Native vs Semantic Search
//!
//! [`ZoteroReadService::search_items`] performs Zotero-native metadata search
//! (the `q` query parameter). This is distinct from semantic retrieval (Qdrant)
//! — see `ARCHITECTURE.md` invariant #8. The two search paths must not be
//! merged.

use crate::integrations::ZoteroApiError;
use crate::integrations::ZoteroConfig;
use crate::integrations::extract_version;
use crate::integrations::parse_library_type;
use crate::integrations::zotero_web::Client as WebClient;
use crate::integrations::zotero_web::types;
use progenitor_client::{Error as ProgenitorError, ResponseValue};

/// A read response carrying the Zotero library version context.
///
/// The Zotero API returns `Last-Modified-Version` on every read response. This
/// wrapper preserves that version so downstream write/sync flows can forward it
/// as `If-Unmodified-Since-Version` (optimistic concurrency) without an extra
/// GET to discover the current version.
///
/// `library_version` is `Option` because the header may be absent on some
/// responses (e.g. error fallbacks); callers decide how to handle `None`.
#[derive(Debug, Clone)]
pub struct VersionedResponse<T> {
    /// The decoded response payload.
    pub data: T,
    /// The `Last-Modified-Version` header value, when present.
    pub library_version: Option<i64>,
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

#[derive(Debug, Clone)]
pub struct ZoteroReadService {
    /// Progenitor-generated client targeting the local API base URL.
    client: WebClient,
    /// Active library type (`"users"` or `"groups"`) from configuration.
    library_type: String,
    /// Active library ID parsed from configuration.
    library_id: i64,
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
        let client = config.local_client().map_err(ReadError::from)?;
        let library_id = parse_library_id(&config.library_id).map_err(ReadError::from)?;
        Ok(Self {
            client,
            library_type: config.library_type.clone(),
            library_id,
        })
    }

    /// Creates a read service from an existing [`zotero_web::Client`] and
    /// explicit library identity.
    ///
    /// Used by tests and by callers that already hold a configured client.
    /// The client should be constructed with the local base URL to respect
    /// the routing boundary.
    #[allow(dead_code)]
    pub fn with_client(client: WebClient, library_type: &str, library_id: i64) -> Self {
        Self {
            client,
            library_type: library_type.to_owned(),
            library_id,
        }
    }

    /// Retrieves a single item by key from the local API.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn get_item(&self, item_key: &str) -> Result<VersionedResponse<types::Item>, ReadError> {
        let lt = parse_library_type::<types::GetItemLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let rv = self
            .client
            .get_item()
            .library_type(lt)
            .library_id(self.library_id)
            .item_key(ik)
            .zotero_api_version(3)
            .send()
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

    /// Retrieves the child items (notes, attachments) of a parent item.
    ///
    /// Uses the active library identity stored in the service.
    ///
    /// Used by `zotero_get_items` with `include` expansions (group 2).
    #[allow(dead_code)]
    pub async fn get_item_children(&self, item_key: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::ListItemChildrenLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let rv = self
            .client
            .list_item_children()
            .library_type(lt)
            .library_id(self.library_id)
            .item_key(ik)
            .zotero_api_version(3)
            .send()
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
    pub async fn search_items(&self, query: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt =
            parse_library_type::<types::ListItemsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let rv = self
            .client
            .list_items()
            .library_type(lt)
            .library_id(self.library_id)
            .q(query)
            .zotero_api_version(3)
            .send()
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Lists all collections in the library.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn list_collections(&self) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let lt = parse_library_type::<types::ListCollectionsLibraryType>(&self.library_type)
            .map_err(ZoteroApiError::Config)?;

        let rv = self
            .client
            .list_collections()
            .library_type(lt)
            .library_id(self.library_id)
            .zotero_api_version(3)
            .send()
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

        let rv = self
            .client
            .list_collection_items()
            .library_type(lt)
            .library_id(self.library_id)
            .collection_key(ck)
            .zotero_api_version(3)
            .send()
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Lists all tags in the library.
    ///
    /// Uses the active library identity stored in the service.
    pub async fn list_tags(&self) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let lt =
            parse_library_type::<types::ListTagsLibraryType>(&self.library_type).map_err(ZoteroApiError::Config)?;

        let rv = self
            .client
            .list_tags()
            .library_type(lt)
            .library_id(self.library_id)
            .zotero_api_version(3)
            .send()
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }
}

// --- Helpers ---

/// Converts a progenitor [`ResponseValue<T>`] into a [`VersionedResponse<T>`],
/// extracting the `Last-Modified-Version` header.
fn versioned<T>(rv: ResponseValue<T>) -> VersionedResponse<T> {
    let library_version = extract_version(rv.headers());
    let data = rv.into_inner();
    VersionedResponse {
        data,
        library_version,
    }
}

/// Parses a library ID string into an `i64`.
///
/// The local API uses `0` for the locally logged-in user. The MCP tool
/// parameters accept strings for flexibility; this helper converts at the
/// service boundary.
fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    s.parse::<i64>().map_err(|_| ZoteroApiError::Config(format!("invalid library ID (not a number): {s}")))
}

/// Maps a progenitor [`Error<()>`] to a [`ZoteroApiError`].
///
/// Error responses with an HTTP status (e.g. 404 Not Found) map to
/// [`ZoteroApiError::Api`]; transport-level and request-construction errors
/// map to [`ZoteroApiError::Http`] or [`ZoteroApiError::Config`].
fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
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
}
