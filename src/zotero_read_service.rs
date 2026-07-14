#![allow(dead_code)]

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

use crate::integrations::ZoteroConfig;
use crate::integrations::zotero_local::{VersionedResponse, ZoteroLocalClient};
use crate::integrations::zotero_web::types;

/// Errors from Zotero read operations.
///
/// Uses `thiserror` per `ARCHITECTURE.md`: the service layer exposes matchable
/// error variants so callers (MCP handlers, index pipeline) can distinguish
/// transport failures from Zotero-level API errors and configuration issues.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    /// An HTTP request failed at the transport level.
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// The Zotero API returned a non-success status with a message.
    #[error("Zotero API error: {status} - {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Error message from the response body or a generic description.
        message: String,
    },

    /// Configuration is missing or invalid for the requested operation.
    #[error("Configuration error: {0}")]
    Config(String),
}

impl From<crate::integrations::ZoteroApiError> for ReadError {
    /// Maps the integration-layer error to the read-service error.
    ///
    /// This keeps the read service decoupled from the integration error enum
    /// while preserving the variant structure (Http / Api / Config).
    fn from(e: crate::integrations::ZoteroApiError) -> Self {
        match e {
            crate::integrations::ZoteroApiError::Http(e) => ReadError::Http(e),
            crate::integrations::ZoteroApiError::Api {
                status,
                message,
            } => ReadError::Api {
                status,
                message,
            },
            crate::integrations::ZoteroApiError::Config(msg) => ReadError::Config(msg),
        }
    }
}

/// Shared Zotero read service — routes reads through the local API.
///
/// Constructed from a [`ZoteroConfig`]. Stores a [`ZoteroLocalClient`] (the
/// hand-written local API client). All read methods return
/// [`VersionedResponse<T>`] so callers receive the Zotero library version
/// context needed for downstream write/sync flows.
///
/// ## Routing
///
/// Reads go through the **LOCAL API only** — never the web API. See
/// `ARCHITECTURE.md` invariant #3.
///
/// ## Reuse
///
/// Both the `mcp` subcommand and the `index` subcommand construct this service
/// from the same [`ZoteroConfig`] and reuse the same read logic. MCP handlers
/// are thin adapters — they delegate to this service and add no business logic.
#[derive(Debug, Clone)]
pub(crate) struct ZoteroReadService {
    /// Hand-written local API client (reads only).
    client: ZoteroLocalClient,
}

impl ZoteroReadService {
    /// Creates a new read service from a [`ZoteroConfig`].
    ///
    /// Builds a [`ZoteroLocalClient`] targeting the configured local API base
    /// URL. Returns [`ReadError::Config`] if the client cannot be constructed.
    pub(crate) fn new(config: &ZoteroConfig) -> Result<Self, ReadError> {
        let client = config.local_client().map_err(ReadError::from)?;
        Ok(Self {
            client,
        })
    }

    /// Creates a read service from an existing [`ZoteroLocalClient`].
    ///
    /// Used by tests and by callers that already hold a configured client.
    pub(crate) fn with_client(client: ZoteroLocalClient) -> Self {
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
        self.client.get_item(library_type, library_id, item_key).await.map_err(ReadError::from)
    }

    /// Retrieves the child items (notes, attachments) of a parent item.
    pub(crate) async fn get_item_children(
        &self,
        library_type: &str,
        library_id: &str,
        item_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.client.get_item_children(library_type, library_id, item_key).await.map_err(ReadError::from)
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
        self.client.search_items(library_type, library_id, query).await.map_err(ReadError::from)
    }

    /// Lists all collections in the library.
    pub(crate) async fn list_collections(
        &self,
        library_type: &str,
        library_id: &str,
    ) -> Result<VersionedResponse<Vec<types::Collection>>, ReadError> {
        self.client.list_collections(library_type, library_id).await.map_err(ReadError::from)
    }

    /// Lists the items in a collection.
    pub(crate) async fn get_collection_items(
        &self,
        library_type: &str,
        library_id: &str,
        collection_key: &str,
    ) -> Result<VersionedResponse<Vec<types::Item>>, ReadError> {
        self.client.get_collection_items(library_type, library_id, collection_key).await.map_err(ReadError::from)
    }

    /// Lists all saved searches in the library.
    pub(crate) async fn list_searches(
        &self,
        library_type: &str,
        library_id: &str,
    ) -> Result<VersionedResponse<Vec<types::Search>>, ReadError> {
        self.client.list_searches(library_type, library_id).await.map_err(ReadError::from)
    }

    /// Lists all tags in the library.
    pub(crate) async fn list_tags(
        &self,
        library_type: &str,
        library_id: &str,
    ) -> Result<VersionedResponse<Vec<types::Tag>>, ReadError> {
        self.client.list_tags(library_type, library_id).await.map_err(ReadError::from)
    }

    /// Retrieves the full-text content for an item.
    pub(crate) async fn get_item_fulltext(
        &self,
        library_type: &str,
        library_id: &str,
        item_key: &str,
    ) -> Result<VersionedResponse<types::FulltextContent>, ReadError> {
        self.client.get_item_fulltext(library_type, library_id, item_key).await.map_err(ReadError::from)
    }
}
