//! Curated runtime source facade for semantic indexing.
//!
//! The facade exposes only Zotero-domain records and plain byte streams. It
//! intentionally hides generated SDK clients, routing, and transport-specific
//! service details from semantic orchestration.

use std::future::Future;

use bytes::Bytes;
use futures::stream::BoxStream;

use crate::zotero::indexing_service::{
    AttachmentMetadataResolution, ChangedCollection, ChangedItem, IndexingSourceError, ReconciliationObservations,
};
use crate::zotero::indexing_source::{
    ItemSelector, LibraryIdentity, ObservationSource, ResolvedAttachmentMetadata, ResolvedAttachmentTarget,
    ResolvedParentItem, SourceOutcome,
};

/// Generic runtime IO capability consumed by semantic orchestration.
///
/// Native return-position futures preserve static dispatch and guarantee
/// `Send` without introducing a trait-object hierarchy or repository
/// abstraction.
pub(crate) trait IndexingSource: std::fmt::Debug + Send + Sync {
    /// Configured Zotero library identity.
    fn library(&self) -> LibraryIdentity;

    /// Resolve a parent using the ordinary item-key/exact-title selector.
    fn resolve_parent<'a>(
        &'a self,
        selector: &'a ItemSelector,
    ) -> impl Future<Output = Result<ResolvedParentItem, IndexingSourceError>> + Send + 'a;

    /// Resolve every parent reachable from the uniquely named collection.
    fn collection_parents<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Future<Output = Result<Vec<ResolvedParentItem>, IndexingSourceError>> + Send + 'a;

    /// Enumerate every top-level parent item in the configured library.
    fn all_parents(&self) -> impl Future<Output = Result<Vec<ResolvedParentItem>, IndexingSourceError>> + Send;

    /// Read current metadata for every attachment child without resolving or
    /// downloading its bytes.
    fn attachment_metadata<'a>(
        &'a self,
        parent: &'a ResolvedParentItem,
    ) -> impl Future<Output = Result<Vec<AttachmentMetadataResolution>, IndexingSourceError>> + Send + 'a;

    /// Resolve a metadata record into a local path or deferred Web-binary
    /// descriptor. No bytes are fetched by this operation.
    fn resolve_attachment_bytes<'a>(
        &'a self,
        metadata: &'a ResolvedAttachmentMetadata,
    ) -> impl Future<Output = Result<ResolvedAttachmentTarget, IndexingSourceError>> + Send + 'a;

    /// Open deferred Web bytes for an already validated source descriptor.
    fn open_web_stream<'a>(
        &'a self,
        target: &'a ResolvedAttachmentTarget,
    ) -> impl Future<Output = Result<BoxStream<'static, Result<Bytes, std::io::Error>>, SourceOutcome>> + Send + 'a;
}

/// Explicit-source forwarding surface for reconciliation.
///
/// Every call stays on the requested cursor partition; implementations must
/// not retry a partial local pass on Web or substitute one source's cursor for
/// another.
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) trait IndexingReconciliationSource: std::fmt::Debug + Send + Sync {
    /// Read one stable-version pass using exactly `source`.
    fn read_reconciliation<'a>(
        &'a self,
        source: ObservationSource,
        since: i64,
    ) -> impl Future<Output = Result<ReconciliationObservations, IndexingSourceError>> + Send + 'a;

    /// Fetch changed items using exactly `source`.
    fn fetch_changed_items<'a>(
        &'a self,
        source: ObservationSource,
        keys: &'a [String],
    ) -> impl Future<Output = Result<Vec<ChangedItem>, IndexingSourceError>> + Send + 'a;

    /// Fetch changed collections using exactly `source`.
    fn fetch_changed_collections<'a>(
        &'a self,
        source: ObservationSource,
        keys: &'a [String],
    ) -> impl Future<Output = Result<Vec<ChangedCollection>, IndexingSourceError>> + Send + 'a;
}
