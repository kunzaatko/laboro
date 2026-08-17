//! Shared Zotero read service — routes reads through the local API first.
//!
//! ## Routing Boundary (ARCHITECTURAL INVARIANT)
//!
//! Zotero reads **prefer the LOCAL API** and fall back to an authenticated web
//! API path — see `ARCHITECTURE.md` invariant #3 and the `zotero-read-tools`
//! OpenSpec spec. Writes never route through here; they always go through the
//! web API via [`ZoteroWriteService`][super::zotero_write_service]. The formal
//! local-first / remote-fallback selection policy lives in
//! [`ZoteroDriver::read_service`][super::zotero_driver::ZoteroDriver::read_service].
//!
//! ## Role in the Layering (transitional)
//!
//! In Phase 2 of the `refactor-zotero-library-tools-driver` change this type
//! became a **thin transitional wrapper** over the shared generic substrate,
//! [`ZoteroService`][super::zotero_service::ZoteroService]. Its methods delegate
//! to the corresponding capability-bounded methods on that substrate, which own
//! the gateway-routed request execution. Phase 3 rewires `ZoteroMcpServer` to
//! own a `ZoteroDriver` directly and this wrapper (with its synchronous,
//! unverified construction) is retired.
//!
//! ## Generated Client Reuse
//!
//! All requests execute through the shared configurable `Client` execution
//! gateway around the progenitor-generated [`zotero_web::Client`], instantiated
//! against the **local** base URL. The local and web APIs share identical JSON
//! shapes for read responses, so the same generated client methods work against
//! both — the routing boundary is enforced by the base URL plus the selected
//! transport source, not by a separate client type.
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
use crate::integrations::zotero_web::types;
use crate::mcp_server::AttachmentSelectionMode;
use crate::mcp_server::FulltextMode;
use crate::mcp_server::ItemBundle;
use crate::zotero_client::{Client as ZoteroClient, Source, local_policy};
use progenitor_client::Error as ProgenitorError;

#[cfg(test)]
use crate::integrations::{extract_total_results, extract_version};
#[cfg(test)]
use base64::Engine as _;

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

pub(crate) use crate::zotero_service::{CollectionListParams, SearchParams, TagListParams};

#[derive(Clone)]
/// Legacy read-service wrapper over the shared generic substrate.
///
/// # Transitional
///
/// This wrapper exists so the MCP server keeps compiling and testing during
/// Phase 2. It wraps a [`ZoteroService`][crate::zotero_service::ZoteroService]
/// over a local transport and delegates all behavior to it. Phase 3 rewires
/// `ZoteroMcpServer` to own a `ZoteroDriver` and selects read services via
/// [`ZoteroDriver::read_service`][crate::zotero_driver::ZoteroDriver::read_service];
/// this wrapper (and its synchronous, unverified construction) is then retired.
pub struct ZoteroReadService {
    inner: crate::zotero_service::ZoteroService<crate::zotero_driver::LocalClient<crate::zotero_driver::Validated>>,
}

impl std::fmt::Debug for ZoteroReadService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZoteroReadService")
            .field("library_type", &self.inner.library_type)
            .field("library_id", &self.inner.library_id)
            .field("has_api_key", &self.inner.api_key.is_some())
            .finish()
    }
}

#[expect(
    dead_code,
    reason = "transitional wrapper impl; removed once the MCP server is rewired to ZoteroDriver in Phase 3"
)]
impl ZoteroReadService {
    /// Constructs the transitional read wrapper for the active configuration.
    ///
    /// Builds a local transport gateway and wraps it as validated WITHOUT
    /// running the network health check (legacy synchronous path; the driver's
    /// async `validate` is the canonical verification flow). Phase 3 replaces
    /// this with `ZoteroDriver`-selected read services.
    pub fn new(config: &ZoteroConfig) -> Result<Self, ReadError> {
        let gateway = ZoteroClient::new(Source::Local, &config.local_base_url, &local_policy());
        let library_id = parse_library_id(&config.library_id).map_err(ReadError::from)?;
        let client = crate::zotero_driver::LocalClient::presumed_validated(gateway);
        Ok(Self {
            inner: crate::zotero_service::ZoteroService::new(client, config, library_id),
        })
    }

    /// Constructs the transitional read wrapper from an existing local gateway
    /// client and explicit library identity (test-support path).
    pub fn with_client(client: crate::integrations::zotero_web::Client, library_type: &str, library_id: i64) -> Self {
        let gateway = ZoteroClient::new(Source::Local, &client.baseurl, &local_policy());
        let client = crate::zotero_driver::LocalClient::presumed_validated(gateway);
        Self {
            inner: crate::zotero_service::ZoteroService {
                client,
                library_type: library_type.to_owned(),
                library_id,
                api_key: None,
            },
        }
    }

    /// Retrieves a single item by key from the local API.
    ///
    /// Delegates to the shared read-capable substrate.
    pub async fn get_item(&self, item_key: &str) -> Result<VersionedResponse<types::Item>, ReadError> {
        self.inner.get_item(item_key).await
    }

    /// Retrieves multiple items by key, collecting partial failures for keys
    /// that could not be resolved.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn get_items(
        &self,
        item_keys: &[String],
    ) -> Result<(Vec<types::Item>, Vec<crate::mcp_server::PartialFailure>, Option<i64>), ReadError> {
        self.inner.get_items(item_keys).await
    }

    /// Retrieves multiple items with optional notes/attachments/fulltext
    /// expansions, returning item bundles, partial failures, warnings, and the
    /// most recent library version.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn get_items_with_expansions(
        &self,
        item_keys: &[String],
        include_notes: bool,
        include_attachments: bool,
        fulltext_mode: FulltextMode,
    ) -> Result<(Vec<ItemBundle>, Vec<crate::mcp_server::PartialFailure>, Vec<String>, Option<i64>), ReadError> {
        self.inner.get_items_with_expansions(item_keys, include_notes, include_attachments, fulltext_mode).await
    }

    /// Resolves the attachment target item key for a parent item based on the
    /// selection mode.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn resolve_attachment_target(
        &self,
        parent_item_key: &str,
        selection_mode: AttachmentSelectionMode,
    ) -> Result<String, ReadError> {
        self.inner.resolve_attachment_target(parent_item_key, selection_mode).await
    }

    /// Retrieves the child items of the given item by key.
    ///
    /// Delegates to the shared read-capable substrate.
    #[allow(dead_code)]
    pub async fn get_item_children(&self, item_key: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.inner.get_item_children(item_key).await
    }

    /// Retrieves child items of the given item, optionally filtered by item
    /// type.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn get_item_children_filtered(
        &self,
        item_key: &str,
        item_type_filter: Option<&str>,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.inner.get_item_children_filtered(item_key, item_type_filter).await
    }

    /// Performs a Zotero-native metadata search by free-text query (`q`).
    ///
    /// Delegates to the shared read-capable substrate.
    #[allow(dead_code)]
    pub async fn search_items(&self, query: &str) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.inner.search_items(query).await
    }

    /// Performs an advanced, paginated item search with filters, sort, and
    /// cursor pagination.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn search_items_advanced(
        &self,
        params: &SearchParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.inner.search_items_advanced(params).await
    }

    /// Lists all collections in the active library.
    ///
    /// Delegates to the shared read-capable substrate.
    #[allow(dead_code)]
    pub async fn list_collections(&self) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        self.inner.list_collections().await
    }

    /// Lists collections with pagination, optionally scoped to a root
    /// collection.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn list_collections_paged(
        &self,
        params: &CollectionListParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        self.inner.list_collections_paged(params).await
    }

    /// Retrieves the items belonging to a collection by its key.
    ///
    /// Delegates to the shared read-capable substrate.
    #[allow(dead_code)]
    pub async fn get_collection_items(
        &self,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.inner.get_collection_items(collection_key).await
    }

    /// Lists all tags in the active library.
    ///
    /// Delegates to the shared read-capable substrate.
    #[allow(dead_code)]
    pub async fn list_tags(&self) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        self.inner.list_tags().await
    }

    /// Lists tags with pagination and optional filters.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn list_tags_paged(
        &self,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        self.inner.list_tags_paged(params).await
    }

    /// Retrieves the full-text content of an item by key.
    ///
    /// Delegates to the shared read-capable substrate.
    pub(crate) async fn get_item_fulltext(
        &self,
        item_key: &str,
    ) -> Result<VersionedResponse<types::FulltextContent>, ReadError> {
        self.inner.get_item_fulltext(item_key).await
    }
}

/// Encodes a pagination offset as an opaque base64 cursor.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn encode_cursor(offset: u64) -> String {
    crate::zotero_service::encode_cursor(offset)
}

/// Decodes an opaque base64 cursor back to a `u64` offset.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn decode_cursor(cursor: Option<&str>) -> Result<u64, ReadError> {
    crate::zotero_service::decode_cursor(cursor)
}

#[allow(dead_code)]
fn build_tag_query(tags_all: &[String], tags_any: &[String]) -> String {
    crate::zotero_service::build_tag_query(tags_all, tags_any)
}

#[allow(dead_code)]
fn build_item_type_query(item_types: &[String]) -> String {
    crate::zotero_service::build_item_type_query(item_types)
}

/// Parses a library ID string into an `i64`.
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn parse_library_id(s: &str) -> Result<i64, ZoteroApiError> {
    crate::zotero_service::parse_library_id(s)
}

/// Maps a progenitor error to a [`ZoteroApiError`].
///
/// Compatibility shim delegating to the shared [`zotero_service`] helper.
pub(crate) fn map_progenitor_error(e: ProgenitorError<()>) -> ZoteroApiError {
    crate::zotero_service::map_progenitor_error(e)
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
