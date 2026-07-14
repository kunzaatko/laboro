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
use crate::integrations::zotero_web::Client as WebClient;
use crate::integrations::zotero_web::types;
use progenitor_client::{Error as ProgenitorError, ResponseValue};

/// Header name for the Zotero library version returned on every response.
const LAST_MODIFIED_VERSION_HEADER: &str = "Last-Modified-Version";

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
pub(crate) struct VersionedResponse<T> {
    /// The decoded response payload.
    pub(crate) data: T,
    /// The `Last-Modified-Version` header value, when present.
    pub(crate) library_version: Option<i64>,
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
pub(crate) struct ReadError(#[from] ZoteroApiError);

impl ReadError {
    /// Returns the underlying integration-layer error.
    ///
    /// Callers match on this to distinguish `Http` / `Api` / `Config` cases.
    pub(crate) fn inner(&self) -> &ZoteroApiError {
        &self.0
    }
}

/// Shared Zotero read service — routes reads through the local API.
///
/// Constructed from a [`ZoteroConfig`]. Stores a progenitor-generated
/// [`zotero_web::Client`] instantiated with the **local** base URL. All read
/// methods return [`VersionedResponse<T>`] so callers receive the Zotero
/// library version context needed for downstream write/sync flows.
///
/// ## Routing
///
/// Reads go through the **LOCAL API only** — never the web API. The routing
/// boundary is enforced by constructing the client with the local base URL
/// (`http://localhost:23119/api/`). See `ARCHITECTURE.md` invariant #3.
///
/// ## Reuse
///
/// Both the `mcp` subcommand and the `index` subcommand construct this service
/// from the same [`ZoteroConfig`] and reuse the same read logic. MCP handlers
/// are thin adapters — they delegate to this service and add no business logic.
#[derive(Debug, Clone)]
pub(crate) struct ZoteroReadService {
    /// Progenitor-generated client targeting the local API base URL.
    client: WebClient,
}

impl ZoteroReadService {
    /// Creates a new read service from a [`ZoteroConfig`].
    ///
    /// Builds a [`zotero_web::Client`] targeting the configured local API base
    /// URL. The local API requires no API key, so this succeeds even without
    /// one configured.
    pub(crate) fn new(config: &ZoteroConfig) -> Result<Self, ReadError> {
        let client = config.local_client().map_err(ReadError::from)?;
        Ok(Self {
            client,
        })
    }

    /// Creates a read service from an existing [`zotero_web::Client`].
    ///
    /// Used by tests and by callers that already hold a configured client.
    /// The client should be constructed with the local base URL to respect
    /// the routing boundary.
    #[allow(dead_code)]
    pub(crate) fn with_client(client: WebClient) -> Self {
        Self {
            client,
        }
    }

    /// Retrieves a single item by key from the local API.
    pub(crate) async fn get_item(
        &self,
        library_type: &str,
        library_id: &str,
        item_key: &str,
    ) -> Result<VersionedResponse<types::Item>, ReadError> {
        let lt = parse_library_type::<types::GetItemLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;
        let ik: types::GetItemItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let rv = self
            .client
            .get_item(lt, lid, &ik, None, None, None, None, None, Some(3))
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Retrieves the child items (notes, attachments) of a parent item.
    pub(crate) async fn get_item_children(
        &self,
        library_type: &str,
        library_id: &str,
        item_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::ListItemChildrenLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;
        let ik: types::ListItemChildrenItemKey =
            item_key.try_into().map_err(|_| ZoteroApiError::Config(format!("invalid item key: {item_key}")))?;

        let rv = self
            .client
            .list_item_children(
                lt, lid, &ik, None, None, None, None, None, None, None, None, None, None, None, None, None,
            )
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Performs a Zotero-native metadata search for items.
    ///
    /// This is the local-API `q` search, distinct from semantic retrieval
    /// (Qdrant) — see `ARCHITECTURE.md` invariant #8.
    pub(crate) async fn search_items(
        &self,
        library_type: &str,
        library_id: &str,
        query: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::ListItemsLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;

        let rv = self
            .client
            .list_items(
                lt,
                lid,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(query),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Lists all collections in the library.
    pub(crate) async fn list_collections(
        &self,
        library_type: &str,
        library_id: &str,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        let lt = parse_library_type::<types::ListCollectionsLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;

        let rv = self
            .client
            .list_collections(
                lt, lid, None, None, None, None, None, None, None, None, None, None, None, None, None, None,
            )
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Lists the items in a collection.
    pub(crate) async fn get_collection_items(
        &self,
        library_type: &str,
        library_id: &str,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        let lt = parse_library_type::<types::ListCollectionItemsLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;
        let ck: types::ListCollectionItemsCollectionKey = collection_key
            .try_into()
            .map_err(|_| ZoteroApiError::Config(format!("invalid collection key: {collection_key}")))?;

        let rv = self
            .client
            .list_collection_items(
                lt, lid, &ck, None, None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None, None,
            )
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }

    /// Lists all tags in the library.
    pub(crate) async fn list_tags(
        &self,
        library_type: &str,
        library_id: &str,
    ) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        let lt = parse_library_type::<types::ListTagsLibraryType>(library_type)?;
        let lid = parse_library_id(library_id)?;

        let rv = self
            .client
            .list_tags(lt, lid, None, None, None, None, None, None, None, None, None, None, None)
            .await
            .map_err(map_progenitor_error)?;

        Ok(versioned(rv))
    }
}

// --- Helpers ---

/// Extracts the `Last-Modified-Version` header from a response header map.
///
/// Returns `None` if the header is absent or unparseable. Read responses
/// generally include it, but callers must handle `None` gracefully.
fn extract_version(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    headers.get(LAST_MODIFIED_VERSION_HEADER).and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<i64>().ok())
}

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

/// Parses a library type string into a progenitor-generated enum.
///
/// Each generated operation has its own `LibraryType` enum (e.g.
/// `GetItemLibraryType`, `ListItemsLibraryType`). These are structurally
/// identical (variants `Users` and `Groups`) but are distinct types. This
/// generic helper reuses the `FromStr` impl that progenitor generates for each
/// enum, avoiding per-operation parser duplication.
fn parse_library_type<T: std::str::FromStr>(s: &str) -> Result<T, ZoteroApiError>
where
    T::Err: std::fmt::Display,
{
    s.parse::<T>().map_err(|e| ZoteroApiError::Config(format!("invalid library type: {s} ({e})")))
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
