//! SDK-backed indexing-source reads for semantic orchestration
//! (`zotero-indexing-source-contract`).
//!
//! This module is the Phase-2 Zotero adapter between the generated SDK and
//! the curated indexing-source records in [`crate::zotero::indexing_source`].
//! It owns:
//!
//! - exact normalized title/key parent resolution (including ambiguity
//!   classification with disambiguators),
//! - recursive direct-child collection traversal with a visited collection
//!   key set,
//! - parent/attachment relationship verification against typed
//!   `parentItem`/`contentType` metadata (never filename suffixes),
//! - complete readable collection-membership metadata with ancestor
//!   resolution,
//! - local-first attachment-byte resolution with a `file://` redirect probe
//!   and Web-binary fallback streams,
//! - stable-version reconciliation reads: paginated `format=versions` maps
//!   with `Last-Modified-Version` capture, batched key fetch, and the one
//!   non-paginated `/deleted` response.
//!
//! Everything here returns curated domain values or plain byte streams;
//! generated SDK response types never cross the Zotero boundary. The SQLite
//! ledger is explicitly out of scope: this module performs reads only and
//! hands observations plus a candidate library version to the Phase-5
//! orchestrator, which owns all persistence and cursor advancement.
//!
//! The generated SDK `ItemData` includes the approved catalog-backed strings
//! and attachment charset, plus the read-specific scalar-or-array relations
//! shape. A generated private projection maps those typed source values into
//! curated parent/attachment records for direct, title, child, and changed-item
//! reads. Parent collection keys are enriched before return with every readable
//! full ancestor path; memberships with incomplete paths are omitted.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::convert::TryInto;
use std::path::PathBuf;
use std::sync::OnceLock;

use futures::StreamExt;
use thiserror::Error;

use crate::integrations::{extract_version, parse_library_type, server_id_from};
use crate::zotero::client::{RequestClass, Source};
use crate::zotero::contracts::{ReadError, map_progenitor_error};
use crate::zotero::driver::{ReadCapable, TransportClient};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{
    AttachmentMediaType, AttachmentPayloadFields, AttachmentSource, CollectionMembership, ItemSelector,
    LibraryIdentity, ObjectVersion, ObservationSource, ParentPayloadFields, ResolvedAttachmentMetadata,
    ResolvedAttachmentTarget, ResolvedParentItem, ServerId, SourceOutcome, TitleDisambiguator, TitleSelector,
    ZoteroObservationIdentity, is_canonical_attachment_key,
};
use crate::zotero::service::ZoteroService;

mod source_projection {
    use super::{IndexingSourceError, validate_item, zotero_datetime};
    use crate::zotero::generated::zotero_web::types;
    use crate::zotero::indexing_source::{
        AttachmentPayloadFields, CuratedCreator, CuratedLink, CuratedTag, ParentPayloadFields,
    };

    include!(concat!(env!("OUT_DIR"), "/zotero_source_projection.rs"));
}

/// Errors raised while resolving indexing sources.
#[derive(Debug, Error)]
pub(crate) enum IndexingSourceError {
    /// A transport/API read failed (already classified by the read layer).
    #[error(transparent)]
    Read(#[from] ReadError),
    /// A configuration-shaped Zotero API failure (e.g. an invalid library
    /// type in the active configuration).
    #[error(transparent)]
    Api(#[from] ZoteroApiError),
    /// A raw-read transport failure.
    #[error("raw transport read failed: {0}")]
    Transport(#[from] reqwest::Error),
    /// The title selector matched more than one parent item.
    #[error("ambiguous title {selector:?}: {count} items match: {candidates:?}")]
    AmbiguousTitle {
        selector: String,
        count: usize,
        candidates: Vec<TitleDisambiguator>,
    },
    /// No collection has the exact requested name.
    #[error("no collection has the exact name {0:?}")]
    CollectionNotFound(String),
    /// More than one collection has the exact requested name.
    #[error("ambiguous collection name {name:?}: matching keys {candidates:?}")]
    AmbiguousCollection {
        name: String,
        candidates: Vec<String>,
    },
    /// No parent item matched the key or normalized title.
    #[error("no parent item matches the selector")]
    ParentNotFound,
    /// No child attachment satisfied the parent/`application/pdf` contract.
    #[error("no compatible PDF attachment under parent {0}")]
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    NoCompatibleAttachment(String),
    /// More than one child attachment satisfied the contract.
    #[error("ambiguous PDF attachments under parent {0}: {1}")]
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    AmbiguousAttachment(String, String),
    /// A raw read could not be decoded into its expected shape.
    #[error("indexing-source decode failed: {0}")]
    Decode(String),
    /// A structured source-resolution outcome that prevents byte access
    /// (retryable unavailability, missing bytes, not configured, or an
    /// incompatible attachment). Callers classify and preserve prior state
    /// per the source-outcome contract.
    #[error("attachment source unavailable: {outcome:?}")]
    SourceUnavailable {
        outcome: SourceOutcome,
    },
}

/// One changed Zotero object version observation: object key and version.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct ChangedVersion {
    pub(crate) key: String,
    pub(crate) version: ObjectVersion,
}

/// The authoritative deleted-key observations from one `/deleted?since=`
/// response. These keys are authoritative permanent-deletion evidence; an
/// isolated item/file 404 is never treated as deletion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct DeletedKeys {
    pub(crate) items: Vec<String>,
    pub(crate) collections: Vec<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) searches: Vec<String>,
}

/// Library-version observations captured from every reconciliation response.
///
/// Zotero documents `Last-Modified-Version` as the library version at the
/// time of each multi-object response; versions are monotonically increasing
/// but not sequential. A reconciliation pass is stable only when every
/// observed response reports the same version; otherwise the pass must
/// restart from the previously committed cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct VersionObservations {
    observed: Vec<Option<i64>>,
}

impl VersionObservations {
    /// Records one response's `Last-Modified-Version` observation.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn observe(&mut self, library_version: Option<i64>) {
        self.observed.push(library_version);
    }

    /// The candidate next library version only when EVERY observed response
    /// reported the same version; `None` when any response omitted the
    /// header, observations disagree, or nothing was observed. A missing
    /// observation is instability, never silently skipped.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn stable_candidate(&self) -> Option<i64> {
        if self.observed.is_empty() {
            return None;
        }
        let first = self.observed[0]?;
        self.observed.iter().all(|version| *version == Some(first)).then_some(first)
    }

    /// Whether responses disagreed (the pass must restart).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn is_unstable(&self) -> bool {
        !self.observed.is_empty() && self.stable_candidate().is_none()
    }
}

/// The complete read-side result of one stable-version reconciliation pass
/// from committed cursor `V` (`zotero-indexing-source-contract` steps 1-5).
///
/// This value carries observations only. Draft construction, the atomic
/// jobs/cursor transaction, and dispatch belong to the semantic orchestrator
/// (Phase 5); Zotero never writes ledger state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct ReconciliationObservations {
    pub(crate) changed_item_versions: Vec<ChangedVersion>,
    pub(crate) changed_collection_versions: Vec<ChangedVersion>,
    pub(crate) deleted: DeletedKeys,
    pub(crate) versions: VersionObservations,
    /// The `Zotero-Server-ID` observed on local reconciliation responses;
    /// `None` for web reads. A changed server ID starts a new local cursor
    /// partition.
    pub(crate) server_id: Option<ServerId>,
    /// Whether the observed server identity is usable for this source's
    /// cursor partition: local reads require every response to report the
    /// same present `Zotero-Server-ID`; Web reads carry no server identity.
    /// `false` marks the pass unusable.
    pub(crate) server_id_stable: bool,
}

impl ReconciliationObservations {
    /// The one cursor gate for a reconciliation pass: the candidate next
    /// library version only when every version observation agrees AND the
    /// observed server identity is usable for this source's partition.
    /// Callers consume this accessor instead of testing the underlying
    /// signals independently.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn stable_candidate(&self) -> Option<i64> {
        if !self.server_id_stable {
            return None;
        }
        self.versions.stable_candidate()
    }
}

/// One curated changed-item record produced by batched key fetch: identity,
/// classification, and (for regular items) the curated payload projection.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct ChangedItem {
    pub(crate) key: String,
    pub(crate) version: ObjectVersion,
    pub(crate) item_type: String,
    pub(crate) parent_item: Option<String>,
    /// Positive operational evidence only; false does not assert that a Web
    /// response with an omitted flag proves the item is not trashed.
    pub(crate) confirmed_trashed: bool,
    /// Curated payload projection for regular (non-attachment) items.
    pub(crate) payload: Option<ParentPayloadFields>,
    /// Attachment metadata for attachment items (filename is NFC-validated
    /// by the freshness contract when a target is built from it).
    pub(crate) attachment: Option<ChangedAttachmentMetadata>,
}

/// Attachment-specific metadata carried on a changed attachment record.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct ChangedAttachmentMetadata {
    pub(crate) payload: AttachmentPayloadFields,
    pub(crate) md5: Option<String>,
    pub(crate) mtime_ms: Option<String>,
}

/// One child-attachment metadata result. The key is retained even when the
/// individual attachment is incompatible or its metadata cannot be curated,
/// allowing the caller to report a per-target warning without aborting sibling
/// resolution.
#[derive(Debug)]
pub(crate) struct AttachmentMetadataResolution {
    pub(crate) key: String,
    pub(crate) result: Result<ResolvedAttachmentMetadata, IndexingSourceError>,
}

/// A curated changed collection record: key, version, name, and parent key.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct ChangedCollection {
    pub(crate) key: String,
    pub(crate) version: ObjectVersion,
    pub(crate) name: String,
    pub(crate) parent_key: Option<String>,
}

/// Page size for paginated reads. Zotero's `format=versions` responses are
/// exempt from the ordinary 100-result maximum, but a bounded page keeps
/// memory predictable and every loop uniform.
const PAGE_LIMIT: u32 = 100;

/// The maximum number of item keys per batched `itemKey` request
/// (Zotero web API limit).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
const MAX_BATCH_KEYS: usize = 50;

/// Lazily-built no-redirect client for the local `file://` redirect probe.
///
/// The shared SDK client follows redirects, and `reqwest` cannot follow a
/// `file://` target, so the local file probe needs the raw `302` response.
/// The probe still executes through the gateway's policy controls. If the
/// no-redirect client cannot be built (an environment failure), the probe
/// degrades to the default redirect policy, where the follow attempt fails
/// and classifies as retryable unavailability.
static LOCAL_FILE_PROBE: OnceLock<reqwest::Client> = OnceLock::new();

fn local_file_probe() -> &'static reqwest::Client {
    LOCAL_FILE_PROBE.get_or_init(|| {
        reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default()
    })
}

/// The indexing-source read surface implemented by any read-capable Zotero
/// service transport.
///
/// `ZoteroDriver` composes this transport-local surface into the curated
/// [`crate::zotero::indexing::IndexingSource`] facade; semantic orchestration
/// never receives the transport-specific service directly.
pub(crate) trait IndexingSourceReads {
    /// Resolves one parent item by canonical key or exact normalized title.
    async fn resolve_parent_item(&self, selector: &ItemSelector) -> Result<ResolvedParentItem, IndexingSourceError>;

    /// Resolves an exact collection name and traverses its descendants.
    async fn resolve_collection_parents_by_name(
        &self,
        name: &str,
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError>;

    /// Enumerates all top-level parent items through ordinary pagination.
    async fn resolve_all_parent_items(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError>;

    /// Reads all direct attachment-child metadata without probing local files
    /// or requesting Web bytes.
    async fn resolve_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError>;

    /// Resolves the byte source only after metadata planning has requested it.
    async fn resolve_attachment_bytes(
        &self,
        library: LibraryIdentity,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError>;

    /// Resolves the compatible PDF attachment under a verified parent using
    /// THIS transport only: a local service probes the local file redirect; a
    /// remote service yields a Web-binary source. The local-to-Web fallback
    /// policy is composed by the driver, which owns both transports.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn resolve_indexing_attachment(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError>;

    /// Resolves the parent items reachable through the union of the selected
    /// collections and all their descendant collections, deduplicated by
    /// stable item key, with complete readable membership paths.
    async fn resolve_collection_parents(
        &self,
        collection_keys: &[String],
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError>;

    /// Probes the local API's item-file redirect and returns the validated
    /// local path when the attachment is locally available. Isolated local
    /// unavailability classifies as retryable/missing, never deletion.
    async fn probe_local_attachment_path(&self, attachment_key: &str) -> Result<PathBuf, SourceOutcome>;

    /// Streams a Web-binary attachment source. Local resolution must have
    /// failed before this is called.
    async fn open_web_binary_stream(
        &self,
        attachment_key: &str,
    ) -> Result<futures::stream::BoxStream<'static, Result<bytes::Bytes, std::io::Error>>, SourceOutcome>;

    /// Reads one stable-version reconciliation pass from `since`.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn read_reconciliation(&self, since: i64) -> Result<ReconciliationObservations, IndexingSourceError>;

    /// Fetches changed items by key in documented batch sizes (max 50 keys
    /// per request), projected into curated records.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn fetch_changed_items(&self, keys: &[String]) -> Result<Vec<ChangedItem>, IndexingSourceError>;

    /// Fetches changed collections by key (one request per key).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn fetch_changed_collections(&self, keys: &[String]) -> Result<Vec<ChangedCollection>, IndexingSourceError>;
}

impl<TClient> IndexingSourceReads for ZoteroService<TClient>
where
    TClient: TransportClient + ReadCapable,
{
    async fn resolve_parent_item(&self, selector: &ItemSelector) -> Result<ResolvedParentItem, IndexingSourceError> {
        match selector {
            ItemSelector::Key(key) => {
                let versioned = self.get_item(key).await?;
                let server_id = versioned.server_id.clone();
                self.curate_parent(versioned.data, server_id).await
            }
            ItemSelector::ExactTitle(selector) => self.resolve_parent_by_title(selector.normalized.as_str()).await,
        }
    }

    async fn resolve_collection_parents_by_name(
        &self,
        name: &str,
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let collections = self.list_all_collections().await?;
        let mut matches: Vec<_> = collections.into_iter().filter(|item| item.data.name == name).collect();
        matches.sort_by(|left, right| left.key.cmp(&right.key));
        match matches.as_slice() {
            [] => Err(IndexingSourceError::CollectionNotFound(name.to_owned())),
            [collection] => self.resolve_collection_parents(std::slice::from_ref(&collection.key)).await,
            _ => Err(IndexingSourceError::AmbiguousCollection {
                name: name.to_owned(),
                candidates: matches.into_iter().map(|collection| collection.key).collect(),
            }),
        }
    }

    async fn resolve_all_parent_items(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut items = Vec::new();
        let mut start = 0_u32;
        loop {
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    async move {
                        sdk.list_items()
                            .library_type(lt)
                            .library_id(library_id)
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned(rv);
            let total = versioned.total_results;
            let server_id = versioned.server_id;
            let page = match versioned.data {
                types::ItemsResponse::ItemArray(page) => page,
                types::ItemsResponse::VersionMap(_) => {
                    return Err(IndexingSourceError::Decode(
                        "all-parent listing unexpectedly returned a versions map".to_owned(),
                    ));
                }
            };
            let page_len = page.len() as u32;
            for item in page {
                // `/items` lists top-level records. Keep the explicit checks so
                // malformed or unusual responses cannot turn notes/children
                // into indexing parents.
                if item.data.item_type == "attachment" || item.data.parent_item.is_some() {
                    continue;
                }
                items.push((item, server_id.clone()));
            }
            if page_len == 0
                || total.map(|total| u64::from(start) + u64::from(page_len) >= total).unwrap_or(page_len < PAGE_LIMIT)
            {
                break;
            }
            start += page_len;
        }

        let mut parents = Vec::with_capacity(items.len());
        for (item, server_id) in items {
            parents.push(self.curate_parent(item, server_id).await?);
        }
        Ok(parents)
    }

    async fn resolve_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError> {
        let (mut children, server_id) = self.list_attachment_children(parent.key.as_str()).await?;

        if let Some(selected) = parent.selected_attachment_key.as_deref() {
            let Some(child) = children.into_iter().find(|item| item.key == selected) else {
                return Ok(vec![AttachmentMetadataResolution {
                    key: selected.to_owned(),
                    result: Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::RetryablyUnavailable {
                            reason: format!("pinned attachment {selected} is absent from the fresh child listing"),
                        },
                    }),
                }]);
            };
            let key = child.key.clone();
            return Ok(vec![AttachmentMetadataResolution {
                key,
                result: self.curate_attachment_metadata(library, parent, &child, server_id),
            }]);
        }

        children.sort_by(|left, right| left.key.cmp(&right.key));
        let mut resolutions = Vec::new();
        for child in children {
            let key = child.key.clone();
            let result = self.curate_attachment_metadata(library, parent, &child, server_id.clone());
            resolutions.push(AttachmentMetadataResolution {
                key,
                result,
            });
        }
        Ok(resolutions)
    }

    async fn resolve_attachment_bytes(
        &self,
        library: LibraryIdentity,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
        let link_mode = metadata.payload.link_mode.as_deref();
        let source = match (self.gateway().source, link_mode) {
            (Source::Local, Some("imported_file" | "imported_url" | "linked_file")) => {
                let path = self.probe_local_attachment_path(&metadata.key).await.map_err(|outcome| {
                    IndexingSourceError::SourceUnavailable {
                        outcome,
                    }
                })?;
                AttachmentSource::LocalStored {
                    path,
                }
            }
            (Source::Remote, Some("imported_file" | "imported_url")) => AttachmentSource::WebBinary {
                filename: metadata.payload.filename.clone(),
                content_type: metadata.payload.content_type.clone(),
                byte_length: metadata.freshness.byte_length,
            },
            (Source::Remote, Some("linked_file")) => {
                return Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::NotConfigured,
                });
            }
            (_, Some("linked_url")) => {
                return Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment {
                        reason: "linked_url attachments are not downloaded by Zotero indexing".to_owned(),
                    },
                });
            }
            _ => {
                return Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment {
                        reason: format!("unsupported Zotero attachment linkMode {link_mode:?}"),
                    },
                });
            }
        };
        attachment_target_from_metadata(library, metadata, source)
    }

    async fn resolve_indexing_attachment(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
        let (mut children, server_id) = self.list_attachment_children(parent.key.as_str()).await?;

        // Attachment-first observation: when the parent record carries the
        // attachment key whose `parentItem` pointed at it, that key pins the
        // target. This keeps refresh runs stable when several children
        // satisfy the compatibility contract, where key-sorted selection
        // would otherwise be arbitrary.
        if let Some(selected) = parent.selected_attachment_key.as_deref() {
            let Some(child) = children.into_iter().find(|item| item.key == selected) else {
                return Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::RetryablyUnavailable {
                        reason: format!("pinned attachment {selected} is absent from the fresh child listing"),
                    },
                });
            };
            let metadata = self.curate_attachment_metadata(library, parent, &child, server_id)?;
            return self.resolve_attachment_bytes(library, &metadata).await;
        }

        children.sort_by(|left, right| left.key.cmp(&right.key));
        let mut compatible = Vec::new();
        for child in children {
            if let Ok(metadata) = self.curate_attachment_metadata(library, parent, &child, server_id.clone()) {
                compatible.push(metadata);
            }
        }
        let attachment = match compatible.as_slice() {
            [] => return Err(IndexingSourceError::NoCompatibleAttachment(parent.key.clone())),
            [one] => one,
            many => {
                return Err(IndexingSourceError::AmbiguousAttachment(
                    parent.key.clone(),
                    many.iter().map(|metadata| metadata.key.as_str()).collect::<Vec<_>>().join(", "),
                ));
            }
        };
        self.resolve_attachment_bytes(library, attachment).await
    }

    async fn resolve_collection_parents(
        &self,
        collection_keys: &[String],
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        // 1. Traverse the collection graph breadth-first from every selected
        //    root; the visited set prevents repeated traversal when
        //    overlapping roots, repeated membership, or malformed cycles
        //    expose a key repeatedly.
        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        for key in collection_keys {
            if visited.insert(key.clone()) {
                queue.push_back(key.clone());
            }
        }
        // 2. Collect the directly associated top-level item keys of every
        //    reached collection, deduplicated in stable order.
        let mut item_keys: Vec<String> = Vec::new();
        let mut seen_items: HashSet<String> = HashSet::new();
        while let Some(collection_key) = queue.pop_front() {
            for child in self.list_subcollections(&collection_key).await? {
                if visited.insert(child.key.clone()) {
                    queue.push_back(child.key);
                }
            }
            for item_key in self.collection_item_keys(&collection_key).await? {
                if seen_items.insert(item_key.clone()) {
                    item_keys.push(item_key);
                }
            }
        }

        // 3. Resolve every reached parent item with its complete current
        //    membership metadata. A parent belonging to several reached
        //    collections stays one target.
        let mut resolved = Vec::with_capacity(item_keys.len());
        for item_key in item_keys {
            let versioned = self.get_item(&item_key).await?;
            let server_id = versioned.server_id;
            resolved.push(self.curate_parent(versioned.data, server_id).await?);
        }
        Ok(resolved)
    }

    async fn probe_local_attachment_path(&self, attachment_key: &str) -> Result<PathBuf, SourceOutcome> {
        let url = format!(
            "{}/{}/{}/items/{}/file",
            self.gateway().sdk().baseurl.trim_end_matches('/'),
            self.library_type,
            self.library_id,
            attachment_key
        );
        let response = self
            .gateway()
            .execute_raw(RequestClass::get(), || async {
                local_file_probe().get(&url).header("Zotero-API-Version", 3).send().await
            })
            .await
            .map_err(|_| SourceOutcome::RetryablyUnavailable {
                reason: "local file probe transport failure".to_owned(),
            })?;

        match response.status().as_u16() {
            302 | 303 => {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| SourceOutcome::RetryablyUnavailable {
                        reason: "local file redirect without a Location header".to_owned(),
                    })?;
                let path = validate_file_redirect(location)?;
                // Validation includes a filesystem existence and real open
                // readability check, run outside the async worker per the
                // contract: `is_file()` proves existence, not that the
                // process can open the file for reading.
                let probe_path = path.clone();
                let readable =
                    tokio::task::spawn_blocking(move || probe_local_file(&probe_path)).await.unwrap_or(false);
                if !readable {
                    return Err(SourceOutcome::MissingBytes {
                        reason: format!("local redirect target is not a readable file: {}", path.display()),
                    });
                }
                Ok(path)
            }
            // The local API surfaces missing/unreadable stored files as
            // errors; an isolated 404 is retryable/missing, never deletion.
            404 => Err(SourceOutcome::MissingBytes {
                reason: "local file endpoint reported no stored file".to_owned(),
            }),
            // Authorization failures are configuration problems, never
            // deletion evidence and never transient transport failures.
            401 | 403 => Err(SourceOutcome::NotConfigured),
            status => Err(SourceOutcome::RetryablyUnavailable {
                reason: format!("unexpected local file endpoint status {status}"),
            }),
        }
    }

    async fn open_web_binary_stream(
        &self,
        attachment_key: &str,
    ) -> Result<futures::stream::BoxStream<'static, Result<bytes::Bytes, std::io::Error>>, SourceOutcome> {
        // This is a Web-read capability: a local transport cannot serve it,
        // and the driver composes the local-to-Web fallback policy.
        if self.gateway().source != Source::Remote || self.api_key.is_none() {
            return Err(SourceOutcome::NotConfigured);
        }
        let key: types::DownloadItemFileItemKey =
            attachment_key.try_into().map_err(|_| SourceOutcome::IncompatibleAttachment {
                reason: "invalid attachment key".to_owned(),
            })?;
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(|error| {
            SourceOutcome::RetryablyUnavailable {
                reason: error,
            }
        })?;
        let sdk = self.gateway().sdk().clone();
        let library_id = self.library_id;
        let api_key = self.api_key.clone().unwrap_or_default();
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let key = key.clone();
                let api_key = api_key.clone();
                async move {
                    sdk.download_item_file()
                        .library_type(lt)
                        .library_id(library_id)
                        .item_key(key)
                        .zotero_api_key(api_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(|error| SourceOutcome::RetryablyUnavailable {
                reason: format!("web binary read failed: {error}"),
            })?;
        Ok(rv
            .into_inner()
            .into_inner()
            .map(|chunk| chunk.map_err(|error| std::io::Error::other(error.to_string())))
            .boxed())
    }

    async fn read_reconciliation(&self, since: i64) -> Result<ReconciliationObservations, IndexingSourceError> {
        let mut observations = ReconciliationObservations::default();

        let (item_versions, item_pages) = self.read_item_versions_pages(since).await?;
        observations.changed_item_versions = item_versions;

        let (collection_versions, collection_pages) = self.read_collection_versions_pages(since).await?;
        observations.changed_collection_versions = collection_versions;

        let (deleted, deleted_version, deleted_server) = self.read_deleted(since).await?;
        observations.deleted = deleted;

        // Every page of every response contributes one observation; the
        // deleted response contributes the final one.
        for page in item_pages.iter().chain(collection_pages.iter()) {
            observations.versions.observe(page.library_version);
        }
        observations.versions.observe(deleted_version);

        // The server identity must be identical across every observed
        // response; any disagreement or mix of present/absent marks the
        // partition unstable. A local cursor SHALL include
        // `Zotero-Server-ID`, so a local pass whose responses all omit the
        // header is unusable too; Web reads carry no server identity.
        let mut server_ids: Vec<Option<&ServerId>> =
            item_pages.iter().chain(collection_pages.iter()).map(|page| page.server_id.as_ref()).collect();
        server_ids.push(deleted_server.as_ref());
        let all_absent = server_ids.iter().all(Option::is_none);
        let all_equal = server_ids.iter().all(|id| *id == server_ids[0]);
        observations.server_id = server_ids[0].cloned();
        observations.server_id_stable = match self.gateway().source {
            Source::Local => all_equal && !all_absent,
            Source::Remote => all_equal,
        };

        Ok(observations)
    }

    async fn fetch_changed_items(&self, keys: &[String]) -> Result<Vec<ChangedItem>, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut items = Vec::with_capacity(keys.len());
        let mut collection_nodes = BTreeMap::new();
        for batch in keys.chunks(MAX_BATCH_KEYS) {
            let joined = batch.join(",");
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let joined = joined.clone();
                    async move {
                        sdk.list_items()
                            .library_type(lt)
                            .library_id(library_id)
                            .item_key(joined.as_str())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            match rv.into_inner() {
                types::ItemsResponse::ItemArray(page) => {
                    for item in page {
                        items.push(self.curate_changed_item(item, &mut collection_nodes).await?);
                    }
                }
                types::ItemsResponse::VersionMap(_) => {
                    return Err(IndexingSourceError::Decode(
                        "changed-item batch read unexpectedly returned a versions map".to_owned(),
                    ));
                }
            }
        }
        Ok(items)
    }

    async fn fetch_changed_collections(&self, keys: &[String]) -> Result<Vec<ChangedCollection>, IndexingSourceError> {
        let mut collections = Vec::with_capacity(keys.len());
        for key in keys {
            let collection = self.fetch_collection(key).await?;
            collections.push(ChangedCollection {
                key: collection.key,
                version: collection.version,
                name: collection.name,
                parent_key: collection.parent_key,
            });
        }
        Ok(collections)
    }
}

/// Maps a library-type parse failure into a config read error.
fn config_error(error: String) -> ZoteroApiError {
    ZoteroApiError::Config(error)
}

use crate::integrations::ZoteroApiError;

/// One raw response observation: the `Last-Modified-Version` and
/// `Zotero-Server-ID` header values as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct PageObservation {
    pub(crate) library_version: Option<i64>,
    pub(crate) server_id: Option<ServerId>,
}

/// A fetched collection record.
#[derive(Debug, Clone)]
struct FetchedCollection {
    key: String,
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    version: ObjectVersion,
    name: String,
    parent_key: Option<String>,
}

/// One node of the resolved collection graph with its readable path.
#[derive(Debug, Clone)]
struct CollectionNode {
    name: String,
    parent_key: Option<String>,
}

impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient + ReadCapable,
{
    /// Reads all direct child attachments through the SDK's ordinary paging
    /// controls, retaining one stable server identity across the observation.
    async fn list_attachment_children(
        &self,
        parent_key: &str,
    ) -> Result<(Vec<types::Item>, Option<ServerId>), IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let item_key: types::ListItemChildrenItemKey = parent_key
            .try_into()
            .map_err(|_| IndexingSourceError::Decode(format!("invalid parent item key {parent_key}")))?;
        let mut children = Vec::new();
        let mut start = 0_u32;
        let mut observed_server_id = None;
        loop {
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let page_start = start;
            let page_item_key = item_key.clone();
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let page_item_key = page_item_key.clone();
                    async move {
                        sdk.list_item_children()
                            .library_type(lt)
                            .library_id(library_id)
                            .item_key(page_item_key)
                            .item_type("attachment")
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned(rv);
            match &observed_server_id {
                Some(expected) if expected != &versioned.server_id => {
                    return Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::RetryablyUnavailable {
                            reason: "Zotero server identity changed during attachment-child pagination".to_owned(),
                        },
                    });
                }
                None => observed_server_id = Some(versioned.server_id.clone()),
                _ => {}
            }
            let total = versioned.total_results;
            let page_len = versioned.data.len() as u32;
            children.extend(versioned.data);
            if page_len == 0
                || !total.map(|total| u64::from(start) + u64::from(page_len) < total).unwrap_or(page_len == PAGE_LIMIT)
            {
                break;
            }
            start = start
                .checked_add(page_len)
                .ok_or_else(|| IndexingSourceError::Decode("attachment-child pagination offset overflow".to_owned()))?;
        }
        Ok((children, observed_server_id.flatten()))
    }

    /// Reads every collection page for exact-name selector resolution.
    async fn list_all_collections(&self) -> Result<Vec<types::Collection>, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut collections = Vec::new();
        let mut start = 0_u32;
        loop {
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    async move {
                        sdk.list_collections()
                            .library_type(lt)
                            .library_id(library_id)
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned_collections(rv)?;
            let total = versioned.total_results;
            let page_len = versioned.data.len() as u32;
            collections.extend(versioned.data);
            if page_len == 0
                || total.map(|total| u64::from(start) + u64::from(page_len) >= total).unwrap_or(page_len < PAGE_LIMIT)
            {
                break;
            }
            start += page_len;
        }
        Ok(collections)
    }

    /// Fetches one collection by key through the typed SDK.
    async fn fetch_collection(&self, key: &str) -> Result<FetchedCollection, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let collection_key: types::GetCollectionCollectionKey =
            key.try_into().map_err(|_| IndexingSourceError::Decode(format!("invalid collection key {key}")))?;
        let sdk = self.gateway().sdk().clone();
        let library_id = self.library_id;
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                let collection_key = collection_key.clone();
                async move {
                    sdk.get_collection()
                        .library_type(lt)
                        .library_id(library_id)
                        .collection_key(collection_key)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;
        let versioned = ZoteroService::<TClient>::versioned(rv);
        Ok(FetchedCollection {
            key: versioned.data.key,
            version: ObjectVersion(versioned.data.version),
            name: versioned.data.data.name,
            parent_key: versioned.data.data.parent_collection.and_then(|parent| match parent {
                types::CollectionDataParentCollection::String(key) => Some(key),
                types::CollectionDataParentCollection::Boolean(_) => None,
            }),
        })
    }

    /// Curates one compatible child attachment without touching its bytes.
    fn curate_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
        item: &types::Item,
        server_id: Option<ServerId>,
    ) -> Result<ResolvedAttachmentMetadata, IndexingSourceError> {
        validate_item(item)?;
        validate_item_type(item)?;
        require_not_trashed(item)?;
        if item.data.item_type != "attachment" {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedIncompatibleAttachment {
                    reason: format!("item {} is no longer an attachment", item.key),
                },
            });
        }
        let Some(current_parent) = item.data.parent_item.as_deref() else {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable {
                    reason: format!("attachment {} has no current parentItem metadata", item.key),
                },
            });
        };
        if !is_canonical_attachment_key(current_parent) {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable {
                    reason: format!("attachment {} has invalid current parentItem metadata", item.key),
                },
            });
        }
        if current_parent != parent.key {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedDetached,
            });
        }
        let media = AttachmentMediaType::from_declared(item.data.content_type.as_deref());
        let Some(typed_media) = media.typed.as_ref() else {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::IncompatibleAttachment {
                    reason: format!("attachment {} has missing or invalid contentType metadata", item.key),
                },
            });
        };
        if !media.is_pdf_extraction_target() {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedIncompatibleAttachment {
                    reason: format!("attachment {} has known non-PDF contentType {typed_media}", item.key),
                },
            });
        }
        let payload = source_projection::project_attachment_fields(item)?;
        let version = ObjectVersion(item.version);
        ResolvedAttachmentMetadata::new(
            library,
            item.key.clone(),
            parent.key.clone(),
            version,
            ZoteroObservationIdentity::new(observation_source(self.gateway().source), Some(version), server_id),
            payload,
            item.data.md5.as_deref(),
            item.data.mtime.map(|value| value.to_string()).as_deref(),
            None,
        )
        .map_err(|error| IndexingSourceError::Decode(error.to_string()))
    }

    /// Projects one changed item through the generated source adapter. Parent
    /// memberships are resolved with the same full-path enrichment as direct
    /// reads; one cache is shared across the entire changed-item batch.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn curate_changed_item(
        &self,
        item: types::Item,
        collection_nodes: &mut BTreeMap<String, CollectionNode>,
    ) -> Result<ChangedItem, IndexingSourceError> {
        validate_item(&item)?;
        validate_item_type(&item)?;
        let confirmed_trashed = confirmed_trashed(&item.data)?;
        if item.data.item_type == "attachment" {
            let payload = source_projection::project_attachment_fields(&item)?;
            let item_type = payload
                .item_type
                .clone()
                .ok_or_else(|| IndexingSourceError::Decode("attachment projection omitted itemType".to_owned()))?;
            let parent_item = payload.parent_item.clone();
            Ok(ChangedItem {
                confirmed_trashed,
                key: item.key.clone(),
                version: ObjectVersion(item.version),
                item_type,
                parent_item,
                payload: None,
                attachment: Some(ChangedAttachmentMetadata {
                    payload,
                    md5: item.data.md5.clone(),
                    mtime_ms: item.data.mtime.map(|value| value.to_string()),
                }),
            })
        } else {
            let mut payload = source_projection::project_parent_fields(&item)?;
            payload.collections = self.resolve_membership_records(&item.data.collections, collection_nodes).await?;
            let item_type = payload
                .item_type
                .clone()
                .ok_or_else(|| IndexingSourceError::Decode("parent projection omitted itemType".to_owned()))?;
            Ok(ChangedItem {
                confirmed_trashed,
                key: item.key.clone(),
                version: ObjectVersion(item.version),
                item_type,
                parent_item: item.data.parent_item.clone(),
                payload: Some(payload),
                attachment: None,
            })
        }
    }

    /// Lists the direct child collections of one collection, following
    /// ordinary pagination.
    async fn list_subcollections(&self, collection_key: &str) -> Result<Vec<types::Collection>, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let key: types::ListSubcollectionsCollectionKey = collection_key
            .try_into()
            .map_err(|_| IndexingSourceError::Decode(format!("invalid collection key {collection_key}")))?;
        let mut children = Vec::new();
        let mut start: u32 = 0;
        loop {
            let sdk = self.gateway().sdk().clone();
            let key = key.clone();
            let library_id = self.library_id;
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let key = key.clone();
                    async move {
                        sdk.list_subcollections()
                            .library_type(lt)
                            .library_id(library_id)
                            .collection_key(key)
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let page = rv.into_inner();
            let page_len = page.len() as u32;
            children.extend(page);
            if page_len < PAGE_LIMIT {
                break;
            }
            start += page_len;
        }
        Ok(children)
    }

    /// Lists one collection's directly associated top-level item keys,
    /// following ordinary pagination.
    async fn collection_item_keys(&self, collection_key: &str) -> Result<Vec<String>, IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let key: types::ListCollectionItemsCollectionKey = collection_key
            .try_into()
            .map_err(|_| IndexingSourceError::Decode(format!("invalid collection key {collection_key}")))?;
        let mut keys = Vec::new();
        let mut start: u32 = 0;
        let library_id = self.library_id;
        loop {
            let sdk = self.gateway().sdk().clone();
            let key = key.clone();
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let key = key.clone();
                    async move {
                        sdk.list_collection_items()
                            .library_type(lt)
                            .library_id(library_id)
                            .collection_key(key)
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned(rv);
            let page_len = versioned.data.len() as u32;
            keys.extend(versioned.data.into_iter().map(|item| item.key));
            if page_len < PAGE_LIMIT {
                break;
            }
            start += page_len;
        }
        Ok(keys)
    }

    /// Curates one generated item into a resolved parent record. An
    /// attachment item with a present `parentItem` redirects to that parent
    /// (attachment-first resolution).
    async fn curate_parent(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        validate_item(&item)?;
        validate_item_type(&item)?;
        require_not_trashed(&item)?;
        if item.data.item_type == "attachment" {
            if let Some(parent_key) = item.data.parent_item.clone() {
                if !is_canonical_attachment_key(&parent_key) {
                    return Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::RetryablyUnavailable {
                            reason: format!("attachment {} has invalid current parentItem metadata", item.key),
                        },
                    });
                }
                let versioned = self.get_item(&parent_key).await?;
                let server_id = versioned.server_id;
                // Attachment-first: record which attachment pointed at the
                // parent so later attachment resolution pins this child
                // instead of an arbitrary compatible sibling.
                return self.curate_regular_parent(versioned.data, server_id, Some(item.key.clone())).await;
            }
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable {
                    reason: format!("attachment {} has no current parentItem metadata", item.key),
                },
            });
        }
        self.curate_regular_parent(item, server_id, None).await
    }

    /// Projects a regular (non-attachment) item into the curated record,
    /// resolving its complete current collection membership with full
    /// readable paths (fetching any member collection and its ancestors that
    /// earlier traversal did not reach).
    async fn curate_regular_parent(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
        selected_attachment_key: Option<String>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        validate_item(&item)?;
        validate_item_type(&item)?;
        require_not_trashed(&item)?;
        let mut payload = source_projection::project_parent_fields(&item)?;
        let mut nodes: BTreeMap<String, CollectionNode> = BTreeMap::new();
        payload.collections = self.resolve_membership_records(&item.data.collections, &mut nodes).await?;
        let version = ObjectVersion(item.version);
        Ok(ResolvedParentItem::new(
            item.key.clone(),
            version,
            ZoteroObservationIdentity::new(observation_source(self.gateway().source), Some(version), server_id),
            payload,
            selected_attachment_key,
        ))
    }

    /// Ensures the collection and all of its ancestors are present in the
    /// node map, fetching them on demand. The pending-key set terminates a
    /// malformed ancestor cycle; membership assembly omits that incomplete
    /// record instead of presenting a partial path as complete.
    async fn ensure_collection_path(
        &self,
        key: &str,
        nodes: &mut BTreeMap<String, CollectionNode>,
    ) -> Result<(), IndexingSourceError> {
        let mut pending: Vec<FetchedCollection> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut current = key.to_owned();
        loop {
            if nodes.contains_key(&current) || !seen.insert(current.clone()) {
                break;
            }
            let fetched = self.fetch_collection(&current).await?;
            let parent = fetched.parent_key.clone();
            pending.push(fetched);
            match parent {
                Some(parent_key) => current = parent_key,
                None => break,
            }
        }
        for fetched in pending {
            nodes.insert(
                fetched.key.clone(),
                CollectionNode {
                    name: fetched.name,
                    parent_key: fetched.parent_key,
                },
            );
        }
        Ok(())
    }

    /// Resolves every source membership into a readable full path, adding
    /// fetched nodes to the caller's cache so batch parents can share work.
    async fn resolve_membership_records(
        &self,
        member_keys: &[String],
        nodes: &mut BTreeMap<String, CollectionNode>,
    ) -> Result<Vec<CollectionMembership>, IndexingSourceError> {
        for key in member_keys {
            self.ensure_collection_path(key, nodes).await?;
        }
        Ok(membership_records(member_keys, nodes))
    }

    /// Resolves a parent by exact normalized title: retrieves every result
    /// page of a `titleCreatorYear` search and compares normalized titles,
    /// failing as ambiguous (with disambiguators) or not-found rather than
    /// silently selecting an approximate candidate. The loop terminates with
    /// the server identity of the last observed page, which labels the
    /// curated record's observation.
    async fn resolve_parent_by_title(&self, selector: &str) -> Result<ResolvedParentItem, IndexingSourceError> {
        let normalized = TitleSelector::normalize(selector);
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut matches: Vec<types::Item> = Vec::new();
        let mut start: u32 = 0;
        let final_page_server_id = loop {
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let page_start = start;
            let query = selector.to_owned();
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let query = query.clone();
                    async move {
                        sdk.list_items()
                            .library_type(lt)
                            .library_id(library_id)
                            .q(query)
                            .qmode(types::ItemSearchMode::TitleCreatorYear)
                            .start(page_start)
                            .limit(page_limit())
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned(rv);
            let total = versioned.total_results;
            let page_server_id = versioned.server_id.clone();
            let page = match versioned.data {
                types::ItemsResponse::ItemArray(items) => items,
                types::ItemsResponse::VersionMap(_) => {
                    return Err(IndexingSourceError::Decode(
                        "title search read unexpectedly returned a versions map".to_owned(),
                    ));
                }
            };
            let page_len = page.len() as u32;
            for item in page {
                if item.data.title.as_deref().map(|title| normalized.matches(title)).unwrap_or(false) {
                    matches.push(item);
                }
            }
            let exhausted = total.map(|total| u64::from(start) + u64::from(page_len) >= total).unwrap_or(page_len == 0);
            if exhausted || page_len == 0 {
                break page_server_id;
            }
            start += page_len;
        };
        match matches.len() {
            0 => Err(IndexingSourceError::ParentNotFound),
            1 => {
                let item = matches.remove(0);
                self.curate_parent(item, final_page_server_id).await
            }
            count => Err(IndexingSourceError::AmbiguousTitle {
                selector: normalized.normalized.clone(),
                count,
                candidates: matches.iter().map(disambiguator).collect::<Result<Vec<_>, _>>()?,
            }),
        }
    }

    /// Reads every page of the `items` `format=versions` namespace, returning
    /// the changed key/version pairs and the per-page header observations.
    /// Every page's `Last-Modified-Version` is captured; stability validation
    /// is the caller's strict all-agree rule.
    ///
    /// Deleted items participate in reconciliation, so the read includes
    /// trashed objects (`includeTrashed=1`).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn read_item_versions_pages(
        &self,
        since: i64,
    ) -> Result<(Vec<ChangedVersion>, Vec<PageObservation>), IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut versions: Vec<ChangedVersion> = Vec::new();
        let mut observations: Vec<PageObservation> = Vec::new();
        let mut start: u64 = 0;
        loop {
            let sdk = self.gateway().sdk().clone();
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    async move {
                        sdk.list_items()
                            .library_type(lt)
                            .library_id(self.library_id)
                            .format(types::OutputFormat::Versions)
                            .since(since)
                            .include_trashed(1i64)
                            .limit(page_limit())
                            .start(page_start)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            observations.push(PageObservation {
                library_version: extract_version(rv.headers()),
                server_id: server_id_from(rv.headers()).map(ServerId),
            });
            let page = match rv.into_inner() {
                types::ItemsResponse::VersionMap(page) => page,
                types::ItemsResponse::ItemArray(_) => {
                    return Err(IndexingSourceError::Decode(
                        "item versions read unexpectedly returned an item array".to_owned(),
                    ));
                }
            };
            let page_len = fold_versions_page(&page, &mut versions);
            if page_len < u64::from(PAGE_LIMIT) {
                break;
            }
            start += page_len;
        }
        Ok((versions, observations))
    }

    /// Reads every page of the `collections` `format=versions` namespace,
    /// returning the changed key/version pairs and the per-page header
    /// observations. Mirrors [`Self::read_item_versions_pages`] without the
    /// trashed inclusion: collection deletion is observed through the
    /// collection versions themselves.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn read_collection_versions_pages(
        &self,
        since: i64,
    ) -> Result<(Vec<ChangedVersion>, Vec<PageObservation>), IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let mut versions: Vec<ChangedVersion> = Vec::new();
        let mut observations: Vec<PageObservation> = Vec::new();
        let mut start: u64 = 0;
        loop {
            let sdk = self.gateway().sdk().clone();
            let page_start = start;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    async move {
                        sdk.list_collections()
                            .library_type(lt)
                            .library_id(self.library_id)
                            .format(types::OutputFormat::Versions)
                            .since(since)
                            .limit(page_limit())
                            .start(page_start)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            observations.push(PageObservation {
                library_version: extract_version(rv.headers()),
                server_id: server_id_from(rv.headers()).map(ServerId),
            });
            let page = match rv.into_inner() {
                types::CollectionsResponse::VersionMap(page) => page,
                types::CollectionsResponse::CollectionArray(_) => {
                    return Err(IndexingSourceError::Decode(
                        "collection versions read unexpectedly returned a collection array".to_owned(),
                    ));
                }
            };
            let page_len = fold_versions_page(&page, &mut versions);
            if page_len < u64::from(PAGE_LIMIT) {
                break;
            }
            start += page_len;
        }
        Ok((versions, observations))
    }

    /// Reads the one non-paginated `/deleted?since=` response. Unknown keys
    /// in the live response (e.g. `settings`) are ignored by the typed
    /// decoder.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    async fn read_deleted(
        &self,
        since: i64,
    ) -> Result<(DeletedKeys, Option<i64>, Option<ServerId>), IndexingSourceError> {
        let lt = parse_library_type::<types::LibraryType>(&self.library_type).map_err(config_error)?;
        let sdk = self.gateway().sdk().clone();
        let library_id = self.library_id;
        let rv = self
            .gateway()
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.get_deleted()
                        .library_type(lt)
                        .library_id(library_id)
                        .since(since)
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .map_err(map_progenitor_error)?;
        let library_version = extract_version(rv.headers());
        let server_id = server_id_from(rv.headers()).map(ServerId);
        let deleted = rv.into_inner();
        Ok((
            DeletedKeys {
                items: deleted.items,
                collections: deleted.collections,
                tags: deleted.tags,
                searches: deleted.searches,
            },
            library_version,
            server_id,
        ))
    }
}

/// Folds one `format=versions` page into the accumulated changed-version
/// list, ordered by key so accumulation is deterministic, and returns the
/// page length.
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn fold_versions_page(page: &types::VersionMap, versions: &mut Vec<ChangedVersion>) -> u64 {
    let mut pairs: Vec<ChangedVersion> = page
        .iter()
        .map(|(key, version)| ChangedVersion {
            key: key.clone(),
            version: ObjectVersion(*version),
        })
        .collect();
    pairs.sort_by(|a, b| a.key.cmp(&b.key));
    let page_len = pairs.len() as u64;
    versions.extend(pairs);
    page_len
}

/// Maps a gateway transport to an observation source tag.
const fn observation_source(source: Source) -> ObservationSource {
    match source {
        Source::Local => ObservationSource::Local,
        Source::Remote => ObservationSource::Web,
    }
}

/// Adds the byte-source descriptor to an already validated metadata-only
/// attachment observation.
fn attachment_target_from_metadata(
    library: LibraryIdentity,
    metadata: &ResolvedAttachmentMetadata,
    source: AttachmentSource,
) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
    let media = AttachmentMediaType::from_declared(metadata.payload.content_type.as_deref());
    ResolvedAttachmentTarget::new_with_payload(
        library,
        metadata.key.clone(),
        metadata.parent_key.clone(),
        metadata.version,
        metadata.observation.clone(),
        media,
        metadata.payload.filename.clone(),
        metadata.freshness.md5_hex.clone(),
        metadata.freshness.mtime_ms.map(|value| value.to_string()),
        metadata.freshness.byte_length,
        metadata.payload.link_mode.clone(),
        metadata.payload.clone(),
        source,
    )
    .map_err(|error| IndexingSourceError::Decode(error.to_string()))
}

/// The builder-typed page limit for list operations.
fn page_limit() -> std::num::NonZeroU64 {
    std::num::NonZeroU64::new(u64::from(PAGE_LIMIT)).unwrap_or(std::num::NonZeroU64::MIN)
}

/// Validates the Zotero item envelope before any generated source projection.
fn confirmed_trashed(data: &types::ReadItemData) -> Result<bool, IndexingSourceError> {
    match data.deleted.as_ref() {
        None | Some(types::ReadTrashFlag::Boolean(false)) | Some(types::ReadTrashFlag::Integer(0)) => Ok(false),
        Some(types::ReadTrashFlag::Boolean(true)) | Some(types::ReadTrashFlag::Integer(1)) => Ok(true),
        Some(types::ReadTrashFlag::Integer(_)) => Err(IndexingSourceError::Decode("invalid binary trash flag".into())),
    }
}

fn require_not_trashed(item: &types::Item) -> Result<(), IndexingSourceError> {
    if confirmed_trashed(&item.data)? {
        return Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::ConfirmedTrashed,
        });
    }
    Ok(())
}

fn validate_item(item: &types::Item) -> Result<u64, IndexingSourceError> {
    if !is_canonical_attachment_key(&item.key) {
        return Err(IndexingSourceError::Decode(format!(
            "item envelope key must be eight uppercase ASCII letters or digits: {:?}",
            item.key
        )));
    }
    let version = u64::try_from(item.version)
        .map_err(|_| IndexingSourceError::Decode(format!("item {} envelope version must be non-negative", item.key)))?;
    if let Some(data_key) = &item.data.key
        && data_key != &item.key
    {
        return Err(IndexingSourceError::Decode(format!(
            "item {} data.key contradicts envelope key {:?}",
            item.key, data_key
        )));
    }
    if let Some(data_version) = item.data.version
        && data_version != item.version
    {
        return Err(IndexingSourceError::Decode(format!(
            "item {} data.version {data_version} contradicts envelope version {}",
            item.key, item.version
        )));
    }
    Ok(version)
}

/// Validates the closed Zotero item-type vocabulary used to authorize positive
/// lifecycle proofs. Unknown strings remain retryable source uncertainty; they
/// cannot prove that a formerly indexed attachment changed type.
fn validate_item_type(item: &types::Item) -> Result<(), IndexingSourceError> {
    let known = matches!(
        item.data.item_type.as_str(),
        "annotation"
            | "attachment"
            | "artwork"
            | "audioRecording"
            | "bill"
            | "blogPost"
            | "book"
            | "bookSection"
            | "case"
            | "computerProgram"
            | "conferencePaper"
            | "dataset"
            | "dictionaryEntry"
            | "document"
            | "email"
            | "encyclopediaArticle"
            | "film"
            | "forumPost"
            | "hearing"
            | "instantMessage"
            | "interview"
            | "journalArticle"
            | "letter"
            | "magazineArticle"
            | "manuscript"
            | "map"
            | "newspaperArticle"
            | "note"
            | "patent"
            | "podcast"
            | "preprint"
            | "presentation"
            | "radioBroadcast"
            | "report"
            | "software"
            | "standard"
            | "statute"
            | "thesis"
            | "tvBroadcast"
            | "videoRecording"
            | "webpage"
    );
    if known {
        Ok(())
    } else {
        Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable {
                reason: format!("item {} has unknown itemType metadata", item.key),
            },
        })
    }
}

/// Renders a typed Zotero date-time as the API's second-precision `Z`
/// form used by date-time payload fields.
fn zotero_datetime(value: chrono::DateTime<chrono::offset::Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Builds a brief disambiguator from one candidate using the shared generated
/// source projection, including the item's source date.
fn disambiguator(item: &types::Item) -> Result<TitleDisambiguator, IndexingSourceError> {
    let fields = source_projection::project_parent_fields(item)?;
    let key = fields
        .key
        .ok_or_else(|| IndexingSourceError::Decode("title candidate projection omitted envelope key".to_owned()))?;
    let item_type = fields
        .item_type
        .ok_or_else(|| IndexingSourceError::Decode("title candidate projection omitted itemType".to_owned()))?;
    Ok(TitleDisambiguator {
        key,
        title: fields.title.unwrap_or_default(),
        item_type,
        creators: fields
            .creators
            .iter()
            .filter_map(|creator| {
                creator.name.clone().or_else(|| {
                    let mut parts = Vec::new();
                    if let Some(first) = &creator.first_name {
                        parts.push(first.clone());
                    }
                    if let Some(last) = &creator.last_name {
                        parts.push(last.clone());
                    }
                    (!parts.is_empty()).then(|| parts.join(" "))
                })
            })
            .collect::<Vec<String>>()
            .join(", "),
        date: fields.date.unwrap_or_default(),
    })
}

/// Builds the complete readable membership records for one item's member
/// collection keys from the resolved node map.
fn membership_records(member_keys: &[String], nodes: &BTreeMap<String, CollectionNode>) -> Vec<CollectionMembership> {
    member_keys
        .iter()
        .filter_map(|key| {
            let node = nodes.get(key)?;
            let mut path = node.name.clone();
            let mut cursor = node.parent_key.as_deref();
            let mut visited: HashSet<&str> = HashSet::new();
            visited.insert(key.as_str());
            while let Some(parent_key) = cursor {
                // A malformed ancestor cycle makes this membership's path
                // incomplete. Omit the record instead of presenting a partial
                // path as if it were the full root-to-leaf path.
                if !visited.insert(parent_key) {
                    return None;
                }
                let parent = nodes.get(parent_key)?;
                path = format!("{} / {path}", parent.name);
                cursor = parent.parent_key.as_deref();
            }
            Some(CollectionMembership::new(node.name.clone(), path))
        })
        .collect()
}

/// Proves a local redirect path is an existing, actually openable regular
/// file: `is_file()` alone cannot distinguish a readable file from a
/// permission-denied directory entry. Runs on the blocking thread pool per
/// the local-file contract.
fn probe_local_file(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    std::fs::File::open(path).is_ok()
}

/// Validates a `file://` redirect target and returns its filesystem path.
fn validate_file_redirect(location: &str) -> Result<PathBuf, SourceOutcome> {
    let parsed = url::Url::parse(location).map_err(|_| SourceOutcome::RetryablyUnavailable {
        reason: format!("unparseable local file redirect: {location:?}"),
    })?;
    if parsed.scheme() != "file" {
        return Err(SourceOutcome::RetryablyUnavailable {
            reason: format!("local file redirect used non-file scheme {:?}", parsed.scheme()),
        });
    }
    parsed.to_file_path().map_err(|_| SourceOutcome::RetryablyUnavailable {
        reason: format!("local file redirect is not a filesystem path: {location:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::confirmed_trashed;
    use std::collections::BTreeMap;
    use std::num::NonZeroU64;

    use super::IndexingSourceError;
    use super::IndexingSourceReads;
    use super::PAGE_LIMIT;
    use super::{CollectionNode, membership_records};
    use crate::integrations::{LAST_MODIFIED_VERSION_HEADER, ZoteroConfig};
    use crate::zotero::client::{Client, Source, no_throttle_no_backoff_policies};
    use crate::zotero::driver::{Authenticated, LocalClient, RemoteClient};
    use crate::zotero::generated::zotero_web::types;
    use crate::zotero::indexing_source::{
        AttachmentSource, ItemSelector, LibraryIdentity, LibraryType, ObjectVersion, ObservationSource,
        ParentPayloadFields, ResolvedParentItem, ServerId, SourceOutcome, TitleSelector, ZoteroObservationIdentity,
    };
    use crate::zotero::service::ZoteroService;
    use serde_json::{Map, Value, json};

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    fn config_at(url: &str) -> ZoteroConfig {
        ZoteroConfig {
            local_base_url: url.to_owned(),
            web_base_url: url.to_owned(),
            api_key: None,
            library_id: "0".to_owned(),
            library_type: "users".to_owned(),
        }
    }

    fn local_service(server: &httpmock::MockServer) -> ZoteroService<LocalClient<crate::zotero::driver::Validated>> {
        let client = Client::new(Source::Local, &server.base_url(), &no_throttle_no_backoff_policies().local);
        ZoteroService::new(LocalClient::from_shared_client_for_tests(client), &config_at(&server.base_url()), 0)
    }

    fn remote_service(server: &httpmock::MockServer) -> ZoteroService<RemoteClient<Authenticated>> {
        let client = Client::new(Source::Remote, &server.base_url(), &no_throttle_no_backoff_policies().remote);
        let mut config = config_at(&server.base_url());
        config.api_key = Some("test-api-key".to_owned());
        ZoteroService::new(RemoteClient::from_shared_client_for_tests(client), &config, 0)
    }

    fn mock_raw_item_get(server: &httpmock::MockServer, key: &str, body: &Value) {
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path(format!("/users/0/items/{key}"));
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(body.to_string());
        });
    }

    fn join_json_objects(parts: impl IntoIterator<Item = Value>) -> Value {
        let mut object = Map::new();
        for part in parts {
            if let Value::Object(fields) = part {
                object.extend(fields);
            }
        }
        Value::Object(object)
    }

    fn raw_parent_item(collections: &[&str]) -> Value {
        let mut data = Map::new();
        for group in [
            json!({
                "key": "PARENTAB",
                "version": 8,
                "itemType": "journalArticle",
                "title": "Complete Parent",
                "abstractNote": "Abstract source",
                "shortTitle": "Short title",
                "publicationTitle": "Publication",
                "bookTitle": "Book title",
                "conferenceName": "Conference",
                "proceedingsTitle": "Proceedings",
                "university": "University",
                "publisher": "Publisher",
                "place": "Place",
                "date": "2024",
                "language": "en",
            }),
            json!({
                "volume": "12",
                "issue": "3",
                "pages": "1-9",
                "edition": "Second",
                "series": "Series",
                "seriesTitle": "Series title",
                "DOI": "10.1234/parent",
                "ISBN": "9780000000000",
                "ISSN": "0000-0000",
                "url": "https://example.test/parent",
                "rights": "CC BY",
                "archive": "Archive",
                "archiveLocation": "Box 3",
                "callNumber": "QA76.9",
                "libraryCatalog": "Catalog",
                "extra": "Approved extra",
            }),
            json!({
                "dateAdded": "2026-03-04T05:06:07Z",
                "dateModified": "2026-03-05T05:06:07Z",
                "accessDate": "not-approved",
                "citationKey": "not-approved",
                "md5": "not-model-facing",
                "mtime": 123,
                "unknownExtra": "not-retained"
            }),
            json!({
                "creators": [
                    {"creatorType":"author","firstName":"Ada","lastName":"Lovelace"},
                    {"creatorType":"editor","name":"Research Group"}
                ],
                "tags": [
                    {"tag":"zeta","type":1},
                    {"tag":"alpha","type":0},
                    {"tag":"","type":0}
                ]
            }),
            json!({
                "relations": {
                    "dc:relation": ["https://example.test/items/RELATED02", "https://example.test/items/RELATED01", "https://example.test/items/RELATED02"],
                    "owl:sameAs": "https://example.test/items/SAME0001"
                }
            }),
        ] {
            if let Value::Object(fields) = group {
                data.extend(fields);
            }
        }
        data.insert("collections".into(), json!(collections));

        join_json_objects([
            json!({"key":"PARENTAB","version":8}),
            json!({
                "links": {
                "self": {"href":"https://api.zotero.org/users/0/items/PARENTAB","type":"application/json","length":321},
                "alternate": {"href":"https://example.test/parent","type":"text/html"},
                "up": {"href":"https://example.test/up","type":"application/json"}
                }
            }),
            Value::Object(Map::from_iter([("data".into(), Value::Object(data))])),
        ])
    }

    fn raw_attachment_item() -> Value {
        let data = join_json_objects([
            json!({
                "key": "ATTACHAB",
                "version": 11,
                "itemType": "attachment",
                "parentItem": "PARENTAB",
                "linkMode": "imported_file",
                "title": "Attachment title",
                "contentType": "application/pdf",
                "filename": "Report.pdf",
                "charset": "UTF-8",
            }),
            json!({
                "dateAdded": "2026-03-04T05:06:07Z",
                "dateModified": "2026-03-05T05:06:07Z",
                "tags": [{"tag":"scanned","type":0}],
                "relations": {
                    "dc:relation": ["https://example.test/items/RELATED02", "https://example.test/items/RELATED01"],
                    "owl:sameAs": "https://example.test/items/SAME0001"
                },
                "md5": "0123456789abcdef0123456789abcdef",
                "mtime": 123456,
                "accessDate": "not-approved"
            }),
        ]);
        join_json_objects([
            json!({"key":"ATTACHAB","version":11}),
            json!({
                "links": {
                "self": {"href":"https://api.zotero.org/users/0/items/ATTACHAB","type":"application/json"},
                "alternate": {"href":"https://example.test/attachment","type":"text/html"},
                "enclosure": {"href":"https://example.test/file.pdf","type":"application/pdf"}
                }
            }),
            Value::Object(Map::from_iter([("data".into(), data)])),
        ])
    }

    fn expected_parent_payload() -> Value {
        join_json_objects([
            json!({
                "key":"PARENTAB",
                "itemType":"journalArticle",
                "title":"Complete Parent",
                "abstractNote":"Abstract source",
                "shortTitle":"Short title",
                "publicationTitle":"Publication",
                "bookTitle":"Book title",
                "conferenceName":"Conference",
                "proceedingsTitle":"Proceedings",
                "university":"University",
                "publisher":"Publisher",
                "place":"Place",
                "date":"2024",
                "language":"en",
                "volume":"12",
                "issue":"3"
            }),
            json!({
                "pages":"1-9",
                "edition":"Second",
                "series":"Series",
                "seriesTitle":"Series title",
                "DOI":"10.1234/parent",
                "ISBN":"9780000000000",
                "ISSN":"0000-0000",
                "url":"https://example.test/parent",
                "rights":"CC BY",
                "archive":"Archive",
                "archiveLocation":"Box 3",
                "callNumber":"QA76.9",
                "libraryCatalog":"Catalog",
                "extra":"Approved extra",
                "version":8,
                "dateAdded":"2026-03-04T05:06:07Z",
                "dateModified":"2026-03-05T05:06:07Z"
            }),
            json!({
                "creators":[
                    {"creatorType":"author","firstName":"Ada","lastName":"Lovelace"},
                    {"creatorType":"editor","name":"Research Group"}
                ],
                "tags":[{"tag":"alpha","type":0},{"tag":"zeta","type":1}],
                "collections":[
                    {"name":"Another Leaf","path":"External Root / Another Leaf"},
                    {"name":"External Leaf","path":"External Root / External Leaf"}
                ]
            }),
            json!({
                "relations":{
                    "dc:relation":["https://example.test/items/RELATED01","https://example.test/items/RELATED02"],
                    "owl:sameAs":["https://example.test/items/SAME0001"]
                },
                "links":{
                    "self":{"href":"https://api.zotero.org/users/0/items/PARENTAB","type":"application/json"},
                    "alternate":{"href":"https://example.test/parent","type":"text/html"}
                }
            }),
        ])
    }

    fn expected_attachment_payload() -> Value {
        join_json_objects([
            json!({
                "key":"ATTACHAB",
                "itemType":"attachment",
                "parentItem":"PARENTAB",
                "linkMode":"imported_file",
                "title":"Attachment title",
                "contentType":"application/pdf",
                "filename":"Report.pdf",
                "charset":"UTF-8"
            }),
            json!({
                "version":11,
                "dateAdded":"2026-03-04T05:06:07Z",
                "dateModified":"2026-03-05T05:06:07Z",
                "tags":[{"tag":"scanned","type":0}]
            }),
            json!({
                "relations":{
                    "dc:relation":["https://example.test/items/RELATED01","https://example.test/items/RELATED02"],
                    "owl:sameAs":["https://example.test/items/SAME0001"]
                },
                "links":{
                    "self":{"href":"https://api.zotero.org/users/0/items/ATTACHAB","type":"application/json"},
                    "alternate":{"href":"https://example.test/attachment","type":"text/html"}
                }
            }),
        ])
    }

    fn mock_collection_path(server: &httpmock::MockServer, key: &str, name: &str, parent: Option<&str>) {
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&key.parse().expect("valid collection key"))
                .zotero_api_version(3);
            then.ok(&collection(key, name, parent)).into_inner();
        });
    }

    fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
        types::Item {
            data: types::ReadItemData {
                item_type: item_type.into(),
                key: Some(key.into()),
                title: Some(title.into()),
                version: Some(version),
                ..Default::default()
            },
            key: key.into(),
            version,
            ..Default::default()
        }
    }

    fn attachment(key: &str, parent_key: &str, content_type: &str) -> types::Item {
        let mut item = item(key, 2, "attachment", "PDF attachment");
        item.data.parent_item = Some(parent_key.into());
        item.data.content_type = Some(content_type.into());
        item.data.filename = Some("paper.pdf".into());
        item.data.md5 = Some("a1b2c3d4e5f60718293a4b5c6d7e8f90".into());
        item.data.link_mode = Some("imported_file".into());
        item
    }

    fn raw_attachment(key: &str, parent_key: &str, content_type: Option<&str>, link_mode: &str) -> Value {
        let mut item = raw_attachment_item();
        item["key"] = json!(key);
        item["data"]["key"] = json!(key);
        item["data"]["parentItem"] = json!(parent_key);
        item["data"]["linkMode"] = json!(link_mode);
        item["data"]["contentType"] = content_type.map_or(Value::Null, |value| json!(value));
        item
    }

    fn parent_with_selected_attachment(selected_attachment_key: Option<&str>) -> ResolvedParentItem {
        let version = ObjectVersion(8);
        ResolvedParentItem::new(
            "PARENTAB".to_owned(),
            version,
            ZoteroObservationIdentity::new(ObservationSource::Local, Some(version), None),
            ParentPayloadFields::default(),
            selected_attachment_key.map(str::to_owned),
        )
    }

    fn raw_parent_with_key(key: &str, title: &str) -> Value {
        let mut item = raw_parent_item(&[]);
        item["key"] = json!(key);
        item["data"]["key"] = json!(key);
        item["data"]["title"] = json!(title);
        item
    }

    #[test]
    fn incomplete_collection_ancestor_chains_are_not_emitted_as_full_paths() {
        let cyclic = BTreeMap::from([
            (
                "COLL0001".to_owned(),
                CollectionNode {
                    name: "One".into(),
                    parent_key: Some("COLL0002".into()),
                },
            ),
            (
                "COLL0002".to_owned(),
                CollectionNode {
                    name: "Two".into(),
                    parent_key: Some("COLL0001".into()),
                },
            ),
        ]);
        assert!(membership_records(&["COLL0001".into()], &cyclic).is_empty());

        let missing_ancestor = BTreeMap::from([(
            "LEAF2345".to_owned(),
            CollectionNode {
                name: "Leaf".into(),
                parent_key: Some("RUTA2345".into()),
            },
        )]);
        assert!(membership_records(&["LEAF2345".into()], &missing_ancestor).is_empty());
    }

    #[tokio::test]
    async fn failed_collection_ancestor_reads_never_return_partial_membership_payloads() {
        let server = httpmock::MockServer::start();
        let mut parent = raw_parent_item(&[]);
        parent["data"]["collections"] = json!(["LEAF2345"]);
        mock_raw_item_get(&server, "PARENTAB", &parent);
        mock_collection_path(&server, "LEAF2345", "Leaf", Some("RUTA2345"));
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/collections/RUTA2345");
            then.status(404).body("missing ancestor");
        });

        let service = local_service(&server);
        let result = service.resolve_parent_item(&ItemSelector::Key("PARENTAB".into())).await;
        assert!(result.is_err(), "a failed ancestor fetch must not become a partial membership path");
    }

    /// Builds a `format=versions` JSON body with `count` distinct canonical
    /// 8-character keys (little-endian base-32 over the Zotero key alphabet,
    /// which excludes `0`, `1`, and `O`).
    fn versions_page_body(count: usize) -> String {
        const ALPHABET: &[u8] = b"23456789ABCDEFGHIJKLMNPQRSTUVWXYZ";
        let mut body = String::from("{");
        for i in 0..count {
            if i > 0 {
                body.push(',');
            }
            let mut n = i;
            let mut key = String::with_capacity(8);
            for _ in 0..8 {
                key.push(ALPHABET[n % ALPHABET.len()] as char);
                n /= ALPHABET.len();
            }
            body.push_str(&format!("\"{key}\": 6"));
        }
        body.push('}');
        body
    }

    // --- pure helpers ---

    #[tokio::test]
    async fn operational_trash_flags_are_positive_evidence_and_never_payload_fields() {
        let server = httpmock::MockServer::start_async().await;
        let service = local_service(&server);
        let library = LibraryIdentity::new(LibraryType::Users, 42);
        let parent = parent_with_selected_attachment(None);
        for flag in [json!(true), json!(1)] {
            let mut raw = raw_attachment_item();
            raw["data"]["deleted"] = flag;
            let item: types::Item = serde_json::from_value(raw).expect("typed read flag");
            assert!(confirmed_trashed(&item.data).expect("positive flag"));
            assert!(matches!(
                service.curate_attachment_metadata(library, &parent, &item, None),
                Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::ConfirmedTrashed
                })
            ));
            let changed = service.curate_changed_item(item, &mut BTreeMap::new()).await.expect("changed metadata");
            assert!(changed.confirmed_trashed);
            let payload = changed.attachment.expect("attachment").payload.to_payload();
            assert!(payload.get("deleted").is_none());
        }
        for flag in [Value::Null, json!(false), json!(0)] {
            let mut raw = raw_attachment_item();
            raw["data"]["deleted"] = flag;
            let item: types::Item = serde_json::from_value(raw).expect("optional read flag");
            assert!(!confirmed_trashed(&item.data).expect("no positive proof"));
        }
        let mut raw = raw_attachment_item();
        raw["data"]["deleted"] = json!(2);
        let item: types::Item = serde_json::from_value(raw).expect("integer is validated at source boundary");
        assert!(confirmed_trashed(&item.data).is_err());
        let mut raw = raw_parent_item(&[]);
        raw["data"]["deleted"] = json!(true);
        let item: types::Item = serde_json::from_value(raw).expect("parent read");
        assert!(matches!(
            service.curate_regular_parent(item, None, None).await,
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedTrashed
            })
        ));
    }

    #[test]
    fn normalization_applies_nfc_whitespace_and_default_case_folding() {
        // NFC: composed e-acute vs decomposed
        let decomposed = "\u{0065}\u{0301}cole";
        let composed = "\u{00e9}cole";
        assert_eq!(TitleSelector::normalize(decomposed), TitleSelector::normalize(composed));
        // default case folding: ß folds to ss
        assert_eq!(TitleSelector::normalize("Straße").normalized, "strasse");
        // whitespace: trim + interior run collapse
        assert_eq!(TitleSelector::normalize("  a\t\tb  ").normalized, "a b");
        // punctuation and accents preserved
        assert_eq!(TitleSelector::normalize("Ünït—Test!").normalized, "ünït—test!");
    }

    #[test]
    fn title_comparison_uses_the_normalized_forms() {
        let selector = TitleSelector::normalize("École Series");
        assert!(selector.matches("école SERIES"));
        assert!(selector.matches("\u{0045}\u{0301}cole\u{00a0}series"));
        assert!(!selector.matches("Ecole Series"));
    }

    #[test]
    fn selector_classification_routes_keys_and_titles() {
        assert_eq!(ItemSelector::parse("ABCD2345"), ItemSelector::Key("ABCD2345".to_owned()));
        let routed = ItemSelector::parse("A Distributed Ledger");
        assert!(matches!(routed, ItemSelector::ExactTitle(_)));
    }

    #[test]
    fn version_observations_report_stability_only_on_agreement() {
        let mut observations = crate::zotero::indexing_service::VersionObservations::default();
        assert!(observations.stable_candidate().is_none());
        observations.observe(Some(7));
        assert_eq!(observations.stable_candidate(), Some(7));
        assert!(!observations.is_unstable());
        observations.observe(Some(9));
        assert!(observations.is_unstable());
        assert!(observations.stable_candidate().is_none());
    }

    #[test]
    fn file_redirects_validate_scheme_and_path() {
        let path = crate::zotero::indexing_service::validate_file_redirect(
            "file:///Users/test/Zotero/storage/ABCD1234/paper.pdf",
        )
        .expect("valid file redirect");
        assert!(path.ends_with("paper.pdf"));
        assert!(crate::zotero::indexing_service::validate_file_redirect("http://evil/paper.pdf").is_err());
        assert!(crate::zotero::indexing_service::validate_file_redirect("not a url").is_err());
    }

    #[test]
    fn source_outcomes_separate_retryability_from_removal_confirmation() {
        for outcome in [
            SourceOutcome::RetryablyUnavailable {
                reason: "unknown".to_owned(),
            },
            SourceOutcome::MissingBytes {
                reason: "missing".to_owned(),
            },
            SourceOutcome::NotConfigured,
        ] {
            assert!(outcome.is_retryable());
            assert!(!outcome.confirms_removal());
        }
        let generic = SourceOutcome::IncompatibleAttachment {
            reason: "metadata is insufficient".to_owned(),
        };
        assert!(!generic.is_retryable());
        assert!(!generic.confirms_removal());
        for outcome in [
            SourceOutcome::ConfirmedDeleted,
            SourceOutcome::ConfirmedTrashed,
            SourceOutcome::ConfirmedDetached,
            SourceOutcome::ConfirmedIncompatibleAttachment {
                reason: "positive current metadata".to_owned(),
            },
        ] {
            assert!(!outcome.is_retryable());
            assert!(outcome.confirms_removal());
        }
    }

    // --- SDK-backed reads over httpmock ---

    #[tokio::test]
    async fn title_resolution_pages_all_results_and_matches_exactly() {
        let server = httpmock::MockServer::start();
        let page_one = vec![item("AAAA2345", 1, "journalArticle", "Something Else")];
        let page_two = vec![item("BBBB2345", 2, "book", "Distributed")];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .q("distributed")
                .qmode(types::ItemSearchMode::TitleCreatorYear)
                .start(0)
                .limit(NonZeroU64::new(100).expect("non-zero"))
                .zotero_api_version(3);
            then.ok(&page_one.into())
                .into_inner()
                .header("Total-Results", "2")
                .header(LAST_MODIFIED_VERSION_HEADER, "5");
        });
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .q("distributed")
                .qmode(types::ItemSearchMode::TitleCreatorYear)
                .start(1)
                .limit(NonZeroU64::new(100).expect("non-zero"))
                .zotero_api_version(3);
            then.ok(&page_two.into())
                .into_inner()
                .header("Total-Results", "2")
                .header(LAST_MODIFIED_VERSION_HEADER, "5");
        });
        // direct lookup for the resolved match
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"BBBB2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&item("BBBB2345", 2, "book", "Distributed")).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "5");
        });

        let service = local_service(&server);
        let resolved = service
            .resolve_parent_item(&ItemSelector::ExactTitle(TitleSelector::normalize("distributed")))
            .await
            .expect("unique title match");
        assert_eq!(resolved.key, "BBBB2345");
        assert_eq!(resolved.payload.title.as_deref(), Some("Distributed"));
        assert_eq!(resolved.version, ObjectVersion(2));
    }

    #[tokio::test]
    async fn raw_local_parent_and_changed_reads_keep_all_approved_fields_and_full_off_subtree_paths() {
        let server = httpmock::MockServer::start();
        let parent = raw_parent_item(&["LEAF2345", "LEAF2346"]);
        mock_raw_item_get(&server, "PARENTAB", &parent);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([parent]).to_string());
        });
        mock_collection_path(&server, "LEAF2345", "External Leaf", Some("RUTA2345"));
        mock_collection_path(&server, "LEAF2346", "Another Leaf", Some("RUTA2345"));
        mock_collection_path(&server, "RUTA2345", "External Root", None);

        let service = local_service(&server);
        let direct = service
            .resolve_parent_item(&ItemSelector::Key("PARENTAB".into()))
            .await
            .expect("raw direct item is curated");
        let changed =
            service.fetch_changed_items(&["PARENTAB".into()]).await.expect("raw changed item is curated and enriched");
        let changed_parent = changed[0].payload.as_ref().expect("regular item payload");
        let direct_payload = crate::semantic::zotero_payload::parent_item_part(&direct).expect("final part");
        let direct_value = Value::Object(direct_payload.value);
        let expected = expected_parent_payload();
        assert_eq!(direct_value, changed_parent.to_payload());
        assert_eq!(direct_value, expected);
        assert_eq!(changed_parent.collections.len(), 2, "memberships outside any selector are enriched");
        for forbidden in ["accessDate", "citationKey", "unknownExtra", "md5", "mtime", "LEAF2345"] {
            assert!(!direct_value.to_string().contains(forbidden), "unapproved value {forbidden} must not leak");
        }
        assert!(direct_value["links"].get("up").is_none(), "unsupported link relations must not leak");
    }

    #[tokio::test]
    async fn raw_web_direct_and_changed_reads_keep_complete_attachment_projection() {
        let server = httpmock::MockServer::start();
        let parent_body = raw_parent_item(&["LEAF2345", "LEAF2346"]);
        let attachment_body = raw_attachment_item();
        mock_raw_item_get(&server, "PARENTAB", &parent_body);
        mock_collection_path(&server, "LEAF2345", "External Leaf", Some("RUTA2345"));
        mock_collection_path(&server, "LEAF2346", "Another Leaf", Some("RUTA2345"));
        mock_collection_path(&server, "RUTA2345", "External Root", None);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([attachment_body.clone()]).to_string());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "PARENTAB");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([parent_body]).to_string());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "ATTACHAB");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([attachment_body.clone()]).to_string());
        });

        let service = remote_service(&server);
        let direct_parent = service
            .resolve_parent_item(&ItemSelector::Key("PARENTAB".into()))
            .await
            .expect("raw web parent is curated");
        let changed_parent =
            service.fetch_changed_items(&["PARENTAB".into()]).await.expect("raw web changed parent is curated");
        let direct_parent_payload = Value::Object(
            crate::semantic::zotero_payload::parent_item_part(&direct_parent).expect("parent part").value,
        );
        let changed_parent_payload = changed_parent[0].payload.as_ref().expect("changed parent payload").to_payload();
        let expected_parent = expected_parent_payload();
        assert_eq!(direct_parent_payload, expected_parent);
        assert_eq!(changed_parent_payload, expected_parent);
        assert_eq!(direct_parent.payload.collections.len(), 2);
        assert_eq!(changed_parent[0].payload.as_ref().expect("changed parent payload").collections.len(), 2);

        let target = service
            .resolve_indexing_attachment(LibraryIdentity::new(LibraryType::Users, 0), &direct_parent)
            .await
            .expect("raw web child is selected and curated");
        assert!(matches!(target.source, AttachmentSource::WebBinary { .. }));
        assert_eq!(target.parent_key, "PARENTAB");
        assert_eq!(target.freshness.filename, "Report.pdf");
        assert_eq!(target.freshness.md5_hex.as_deref(), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(target.freshness.mtime_ms, Some(123456));
        let changed_attachment =
            service.fetch_changed_items(&["ATTACHAB".into()]).await.expect("raw web changed attachment is curated");
        let changed_payload =
            &changed_attachment[0].attachment.as_ref().expect("changed attachment projection").payload;
        let changed_metadata = changed_attachment[0].attachment.as_ref().expect("changed attachment metadata");
        assert_eq!(changed_metadata.md5.as_deref(), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(changed_metadata.mtime_ms.as_deref(), Some("123456"));
        let target_payload = target.payload.to_payload();
        assert_eq!(target_payload, changed_payload.to_payload());
        assert_eq!(target_payload, expected_attachment_payload());
        for forbidden in ["md5", "mtime", "accessDate", "enclosure"] {
            assert!(!target_payload.to_string().contains(forbidden), "unapproved value {forbidden} must not leak");
        }
    }

    #[tokio::test]
    async fn raw_local_attachment_projection_reaches_target_and_changed_payload() {
        let server = httpmock::MockServer::start();
        let parent_body = raw_parent_item(&[]);
        let attachment_body = raw_attachment_item();
        mock_raw_item_get(&server, "PARENTAB", &parent_body);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([attachment_body.clone()]).to_string());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("itemKey", "ATTACHAB");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([attachment_body]).to_string());
        });

        let existing = tempfile::NamedTempFile::new().expect("test-owned local file");
        let existing_path = existing.path().to_owned();
        let location = url::Url::from_file_path(&existing_path).expect("file URL").to_string();
        server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/ATTACHAB/file");
            then.status(302).header("Location", location.clone());
        });

        let service = local_service(&server);
        let parent = service
            .resolve_parent_item(&ItemSelector::Key("PARENTAB".into()))
            .await
            .expect("raw local parent is curated");
        let target = service
            .resolve_indexing_attachment(LibraryIdentity::new(LibraryType::Users, 0), &parent)
            .await
            .expect("raw local child is selected and curated");
        let AttachmentSource::LocalStored {
            path,
        } = &target.source
        else {
            panic!("local file redirect should produce a local stored source");
        };
        assert_eq!(path, &existing_path);

        let changed =
            service.fetch_changed_items(&["ATTACHAB".into()]).await.expect("raw local changed attachment is curated");
        let changed_metadata = changed[0].attachment.as_ref().expect("changed attachment projection");
        assert_eq!(changed_metadata.payload.to_payload(), expected_attachment_payload());
        assert_eq!(target.payload.to_payload(), expected_attachment_payload());
        assert_eq!(target.payload.to_payload(), changed_metadata.payload.to_payload());
        assert_eq!(target.freshness.md5_hex.as_deref(), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(target.freshness.mtime_ms, Some(123456));
    }

    #[tokio::test]
    async fn raw_item_projection_rejects_negative_or_contradictory_envelope_identity() {
        let server = httpmock::MockServer::start();
        let mut negative = raw_parent_item(&[]);
        negative["key"] = json!("NEGVER23");
        negative["version"] = json!(-1);
        negative["data"]["key"] = json!("NEGVER23");
        negative["data"]["version"] = json!(-1);
        mock_raw_item_get(&server, "NEGVER23", &negative);

        let mut key_mismatch = raw_parent_item(&[]);
        key_mismatch["key"] = json!("BADKEY23");
        key_mismatch["data"]["key"] = json!("GHER2345");
        mock_raw_item_get(&server, "BADKEY23", &key_mismatch);

        let mut version_mismatch = raw_parent_item(&[]);
        version_mismatch["key"] = json!("VERC2345");
        version_mismatch["data"]["key"] = json!("VERC2345");
        version_mismatch["data"]["version"] = json!(9);
        mock_raw_item_get(&server, "VERC2345", &version_mismatch);

        let service = local_service(&server);
        for key in ["NEGVER23", "BADKEY23", "VERC2345"] {
            assert!(
                matches!(
                    service.resolve_parent_item(&ItemSelector::Key(key.into())).await,
                    Err(IndexingSourceError::Decode(_))
                ),
                "invalid envelope identity for {key} must fail before projection"
            );
        }
    }

    #[tokio::test]
    async fn attachment_metadata_resolution_returns_all_pdf_metadata_without_resolving_bytes() {
        let server = httpmock::MockServer::start();
        let mut invalid_digest = raw_attachment("BADMD501", "PARENTAB", Some("application/pdf"), "imported_file");
        invalid_digest["data"]["md5"] = json!("not-an-md5");
        let first_page = json!([
            raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file"),
            raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_url"),
            raw_attachment("HTML0001", "PARENTAB", Some("text/html"), "linked_url"),
            raw_attachment("NOMIME01", "PARENTAB", None, "imported_file"),
            invalid_digest
        ]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment")
                .query_param("start", "0");
            then.status(200)
                .header("Total-Results", "6")
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(first_page.to_string());
        });
        let second_page = json!([raw_attachment("PDF00003", "PARENTAB", Some("application/pdf"), "imported_file")]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment")
                .query_param("start", "5");
            then.status(200)
                .header("Total-Results", "6")
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(second_page.to_string());
        });
        let file_probes = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path_matches(
                regex::Regex::new(r"^/users/0/items/(BADMD501|PDF00001|PDF00002|PDF00003|HTML0001|NOMIME01)/file$")
                    .expect("valid regex"),
            );
            then.status(404);
        });

        let service = local_service(&server);
        let resolutions = service
            .resolve_attachment_metadata(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(None),
            )
            .await
            .expect("metadata is available independent of local bytes");
        assert_eq!(
            resolutions.iter().map(|resolution| resolution.key.as_str()).collect::<Vec<_>>(),
            ["BADMD501", "HTML0001", "NOMIME01", "PDF00001", "PDF00002", "PDF00003"]
        );
        assert_eq!(
            resolutions.iter().filter(|resolution| resolution.result.is_ok()).count(),
            3,
            "all compatible PDFs across pages are returned independently"
        );
        for resolution in resolutions.iter().filter(|resolution| resolution.result.is_err()) {
            if resolution.key == "BADMD501" {
                assert!(matches!(&resolution.result, Err(IndexingSourceError::Decode(_))));
            } else if resolution.key == "HTML0001" {
                assert!(matches!(
                    &resolution.result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::ConfirmedIncompatibleAttachment { .. }
                    })
                ));
            } else {
                assert!(matches!(
                    &resolution.result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::IncompatibleAttachment { .. }
                    })
                ));
            }
        }
        file_probes.assert_calls(0);
    }

    #[tokio::test]
    async fn raw_child_metadata_distinguishes_unknown_fields_from_removal_proof() {
        use super::AttachmentMetadataResolution;

        fn outcome_for<'a>(items: &'a [AttachmentMetadataResolution], key: &str) -> &'a SourceOutcome {
            let resolution = items.iter().find(|item| item.key == key).expect("resolution exists");
            match &resolution.result {
                Err(IndexingSourceError::SourceUnavailable {
                    outcome,
                }) => outcome,
                other => panic!("expected a structured source outcome for {key}, got {other:?}"),
            }
        }

        let server = httpmock::MockServer::start();
        let mut missing_parent = raw_attachment("NPRN2345", "PARENTAB", Some("application/pdf"), "imported_file");
        missing_parent["data"]["parentItem"] = Value::Null;
        let malformed_parent = raw_attachment("BADPAR23", "not-a-key", Some("application/pdf"), "imported_file");
        let different_parent = raw_attachment("DETACH01", "OTHERPAR", Some("application/pdf"), "imported_file");
        let missing_mime = raw_attachment("NOMIME01", "PARENTAB", None, "imported_file");
        let invalid_mime = raw_attachment("BADMIME1", "PARENTAB", Some("not-a-valid-mime"), "imported_file");
        let known_non_pdf = raw_attachment("TEXTPLN1", "PARENTAB", Some("text/plain"), "imported_file");
        let mut trashed = raw_attachment("TRASHED1", "PARENTAB", Some("application/pdf"), "imported_file");
        trashed["data"]["deleted"] = json!(true);
        let mut changed_type = raw_attachment("NONTYPE1", "PARENTAB", Some("application/pdf"), "imported_file");
        changed_type["data"]["itemType"] = json!("journalArticle");
        let mut unknown_type = raw_attachment("UNKNOWN1", "PARENTAB", Some("application/pdf"), "imported_file");
        unknown_type["data"]["itemType"] = json!("unknownFutureKind");
        unknown_type["data"]["deleted"] = json!(true);
        let mut invalid_envelope = raw_attachment("BADVER01", "PARENTAB", Some("application/pdf"), "imported_file");
        invalid_envelope["data"]["version"] = json!(99);
        invalid_envelope["data"]["deleted"] = json!(true);
        mock_raw_item_get(&server, "NPRN2345", &missing_parent);
        mock_raw_item_get(&server, "BADPAR23", &malformed_parent);
        let children = json!([
            missing_parent,
            malformed_parent,
            different_parent,
            missing_mime,
            invalid_mime,
            known_non_pdf,
            trashed,
            changed_type,
            unknown_type,
            invalid_envelope
        ]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment")
                .query_param("start", "0");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(children.to_string());
        });

        let service = local_service(&server);
        let resolutions = service
            .resolve_attachment_metadata(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(None),
            )
            .await
            .expect("one malformed/unknown child does not abort metadata enumeration");

        for key in ["NPRN2345", "BADPAR23", "UNKNOWN1"] {
            let outcome = outcome_for(&resolutions, key);
            assert!(matches!(outcome, SourceOutcome::RetryablyUnavailable { .. }), "{key}: {outcome:?}");
            assert!(outcome.is_retryable());
            assert!(!outcome.confirms_removal());
        }
        assert!(outcome_for(&resolutions, "DETACH01").confirms_removal());
        assert!(matches!(outcome_for(&resolutions, "DETACH01"), SourceOutcome::ConfirmedDetached));
        for key in ["NOMIME01", "BADMIME1"] {
            let outcome = outcome_for(&resolutions, key);
            assert!(matches!(outcome, SourceOutcome::IncompatibleAttachment { .. }), "{key}: {outcome:?}");
            assert!(!outcome.confirms_removal());
        }
        for key in ["TEXTPLN1", "NONTYPE1", "TRASHED1"] {
            assert!(outcome_for(&resolutions, key).confirms_removal(), "{key} has positive current evidence");
        }
        assert!(matches!(outcome_for(&resolutions, "TEXTPLN1"), SourceOutcome::ConfirmedIncompatibleAttachment { .. }));
        assert!(matches!(outcome_for(&resolutions, "NONTYPE1"), SourceOutcome::ConfirmedIncompatibleAttachment { .. }));
        assert!(matches!(outcome_for(&resolutions, "TRASHED1"), SourceOutcome::ConfirmedTrashed));
        assert!(matches!(
            &resolutions.iter().find(|item| item.key == "BADVER01").expect("envelope row").result,
            Err(IndexingSourceError::Decode(_))
        ));
        for key in ["NPRN2345", "BADPAR23"] {
            let result = service.resolve_parent_item(&ItemSelector::Key(key.to_owned())).await;
            assert!(
                matches!(
                    &result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::RetryablyUnavailable { .. }
                    })
                ),
                "{key}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn metadata_resolution_keeps_only_the_pinned_attachment_when_siblings_exist() {
        let server = httpmock::MockServer::start();
        let children = json!([
            raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file"),
            raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_file")
        ]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
        });

        let service = local_service(&server);
        let resolutions = service
            .resolve_attachment_metadata(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(Some("PDF00002")),
            )
            .await
            .expect("pinned metadata resolves");
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].key, "PDF00002");
        assert!(resolutions[0].result.is_ok());
    }

    #[tokio::test]
    async fn metadata_resolution_keeps_missing_pin_as_an_explicit_outcome() {
        let server = httpmock::MockServer::start();
        let children = json!([raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file")]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
        });

        let service = local_service(&server);
        let resolutions = service
            .resolve_attachment_metadata(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(Some("PDF00002")),
            )
            .await
            .expect("a missing pin is represented per target");
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].key, "PDF00002");
        assert!(matches!(
            &resolutions[0].result,
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable { .. }
            })
        ));
    }

    #[tokio::test]
    async fn legacy_byte_resolver_keeps_missing_parent_metadata_retryable() {
        let server = httpmock::MockServer::start();
        let sibling = raw_attachment("PDF00001", "PARENTAB", Some("application/pdf"), "imported_file");
        let mut pinned = raw_attachment("PDF00002", "PARENTAB", Some("application/pdf"), "imported_file");
        pinned["data"]["parentItem"] = Value::Null;
        let children = json!([sibling, pinned]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment")
                .query_param("start", "0");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
        });
        let file_probe = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/PDF00001/file");
            then.status(404);
        });

        let service = local_service(&server);
        let error = service
            .resolve_indexing_attachment(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(Some("PDF00002")),
            )
            .await
            .expect_err("legacy byte resolution must honor the pin's unknown metadata");
        assert!(matches!(
            error,
            IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable { .. }
            }
        ));
        file_probe.assert_calls(0);
    }

    #[tokio::test]
    async fn fresh_pinned_attachment_metadata_confirms_detachment_without_sibling_fallback() {
        let server = httpmock::MockServer::start();
        let children = json!([raw_attachment("PDF00002", "OTHERPAR", Some("application/pdf"), "imported_file")]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
        });

        let service = local_service(&server);
        let resolutions = service
            .resolve_attachment_metadata(
                LibraryIdentity::new(LibraryType::Users, 0),
                &parent_with_selected_attachment(Some("PDF00002")),
            )
            .await
            .expect("detachment is a per-target outcome");
        assert_eq!(resolutions.len(), 1);
        assert_eq!(resolutions[0].key, "PDF00002");
        assert!(matches!(
            &resolutions[0].result,
            Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedDetached
            })
        ));
    }

    #[tokio::test]
    async fn stored_and_linked_attachment_modes_follow_local_and_web_byte_policy() {
        let server = httpmock::MockServer::start();
        let children = json!([
            raw_attachment("IMPFILE1", "PARENTAB", Some("application/pdf"), "imported_file"),
            raw_attachment("IMPURL01", "PARENTAB", Some("application/pdf"), "imported_url"),
            raw_attachment("LINKFL01", "PARENTAB", Some("application/pdf"), "linked_file"),
            raw_attachment("LINKURL1", "PARENTAB", Some("application/pdf"), "linked_url")
        ]);
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items/PARENTAB/children")
                .query_param("itemType", "attachment");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "11").body(children.to_string());
        });
        let stored = tempfile::NamedTempFile::new().expect("temp file");
        let stored_url = url::Url::from_file_path(stored.path()).expect("file url").to_string();
        let local_probes = server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path_matches(
                regex::Regex::new(r"^/users/0/items/(IMPFILE1|IMPURL01|LINKFL01|LINKURL1)/file$").expect("valid regex"),
            );
            then.status(302).header("Location", stored_url.clone());
        });

        let library = LibraryIdentity::new(LibraryType::Users, 0);
        let parent = parent_with_selected_attachment(None);
        let local = local_service(&server);
        let metadata =
            local.resolve_attachment_metadata(library, &parent).await.expect("all attachment metadata resolves");
        for resolution in &metadata {
            let metadata = resolution.result.as_ref().expect("PDF metadata is valid");
            let result = local.resolve_attachment_bytes(library, metadata).await;
            match resolution.key.as_str() {
                "IMPFILE1" | "IMPURL01" | "LINKFL01" => {
                    assert!(matches!(
                        result.expect("local file redirect resolves").source,
                        AttachmentSource::LocalStored { .. }
                    ));
                }
                "LINKURL1" => assert!(matches!(
                    result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::IncompatibleAttachment { .. }
                    })
                )),
                other => panic!("unexpected attachment key {other}"),
            }
        }
        local_probes.assert_calls(3);

        let remote = remote_service(&server);
        for resolution in &metadata {
            let metadata = resolution.result.as_ref().expect("PDF metadata is valid");
            let result = remote.resolve_attachment_bytes(library, metadata).await;
            match resolution.key.as_str() {
                "IMPFILE1" | "IMPURL01" => assert!(matches!(
                    result.expect("stored Web bytes are deferred").source,
                    AttachmentSource::WebBinary { .. }
                )),
                "LINKFL01" => assert!(matches!(
                    result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::NotConfigured
                    })
                )),
                "LINKURL1" => assert!(matches!(
                    result,
                    Err(IndexingSourceError::SourceUnavailable {
                        outcome: SourceOutcome::IncompatibleAttachment { .. }
                    })
                )),
                other => panic!("unexpected attachment key {other}"),
            }
        }
        local_probes.assert_calls(3);
    }

    #[tokio::test]
    async fn web_binary_stream_returns_plain_bytes_from_raw_response() {
        use futures::StreamExt;

        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/PDF22222/file");
            then.status(200).header("Content-Type", "application/pdf").body("%PDF-data");
        });
        let service = remote_service(&server);
        let stream = service.open_web_binary_stream("PDF22222").await.expect("authenticated Web binary stream opens");
        let chunks = stream.collect::<Vec<_>>().await;
        let bytes = chunks.into_iter().collect::<Result<Vec<_>, _>>().expect("stream chunks contain bytes");
        assert_eq!(bytes.concat(), b"%PDF-data");
    }

    #[tokio::test]
    async fn ambiguous_titles_fail_with_disambiguators() {
        let server = httpmock::MockServer::start();
        let mut creators_one = Vec::new();
        let mut creator = types::Creator {
            creator_type: "author".into(),
            first_name: None,
            last_name: None,
            name: Some("A. Author".into()),
        };
        creators_one.push(creator.clone());
        creator.name = Some("B. Author".into());
        let page = vec![
            {
                let mut first = item("AAAA2345", 1, "journalArticle", "Twins");
                first.data.creators = creators_one.clone();
                first.data.date = Some("2020".into());
                first
            },
            {
                let mut second = item("BBBB2345", 2, "book", "Twins");
                second.data.creators = vec![creator];
                second.data.date = Some("2021".into());
                second
            },
        ];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .q("twins")
                .qmode(types::ItemSearchMode::TitleCreatorYear)
                .zotero_api_version(3);
            then.ok(&page.into()).into_inner().header("Total-Results", "2");
        });

        let service = local_service(&server);
        let error = service
            .resolve_parent_item(&ItemSelector::ExactTitle(TitleSelector::normalize("twins")))
            .await
            .expect_err("ambiguity must fail");
        match error {
            crate::zotero::indexing_service::IndexingSourceError::AmbiguousTitle {
                count,
                candidates,
                ..
            } => {
                assert_eq!(count, 2);
                assert_eq!(candidates.len(), 2);
                assert!(candidates[0].creators.contains("A. Author"));
                assert!(candidates[1].creators.contains("B. Author"));
                assert_eq!(candidates[0].date, "2020");
                assert_eq!(candidates[1].date, "2021");
            }
            other => panic!("expected ambiguity, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn collection_name_resolution_pages_exact_matches_and_reports_stable_ambiguity() {
        let server = httpmock::MockServer::start();
        let first = serde_json::to_value(collection("COLL0001", "Research", None)).expect("serialize collection");
        let second = serde_json::to_value(collection("COLL0002", "Research", None)).expect("serialize collection");
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/collections").query_param("start", "0");
            then.status(200)
                .header("Total-Results", "2")
                .header("Content-Type", "application/json")
                .body(json!([first]).to_string());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/collections").query_param("start", "1");
            then.status(200)
                .header("Total-Results", "2")
                .header("Content-Type", "application/json")
                .body(json!([second]).to_string());
        });

        let service = local_service(&server);
        let error = service
            .resolve_collection_parents_by_name("Research")
            .await
            .expect_err("exact duplicate names across pages are ambiguous");
        assert!(matches!(
            error,
            IndexingSourceError::AmbiguousCollection {
                name,
                candidates
            } if name == "Research" && candidates == ["COLL0001", "COLL0002"]
        ));
    }

    #[tokio::test]
    async fn all_parent_enumeration_pages_and_curates_top_level_items() {
        let server = httpmock::MockServer::start();
        let first = raw_parent_with_key("PARENTAB", "First parent");
        let second = raw_parent_with_key("PARENTXY", "Second parent");
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("start", "0");
            then.status(200)
                .header("Total-Results", "2")
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([first]).to_string());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param("start", "1");
            then.status(200)
                .header("Total-Results", "2")
                .header(LAST_MODIFIED_VERSION_HEADER, "11")
                .header("Content-Type", "application/json")
                .body(json!([second]).to_string());
        });

        let service = local_service(&server);
        let parents = service.resolve_all_parent_items().await.expect("all parent pages resolve");
        assert_eq!(parents.iter().map(|parent| parent.key.as_str()).collect::<Vec<_>>(), ["PARENTAB", "PARENTXY"]);
        assert_eq!(parents[0].payload.title.as_deref(), Some("First parent"));
        assert_eq!(parents[1].payload.title.as_deref(), Some("Second parent"));
    }

    #[tokio::test]
    async fn collection_traversal_reaches_descendants_and_deduplicates() {
        let server = httpmock::MockServer::start();
        // root R1 -> child R2 -> child R3, and R3 links back to R1 (cycle)
        let root = collection("STEM2345", "Root Collection", None);
        let child = collection("CHLD2345", "Child Collection", Some("STEM2345"));
        let grandchild = collection("GRND2345", "Grandchild", Some("CHLD2345"));
        server.list_subcollections(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"STEM2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&vec![child]).into_inner();
        });
        server.list_subcollections(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CHLD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&vec![grandchild]).into_inner();
        });
        server.list_subcollections(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"GRND2345".parse().expect("valid key"))
                .zotero_api_version(3);
            // cycle: grandchild lists root as its child again
            let cycle = collection("STEM2345", "Root Collection", Some("GRND2345"));
            then.ok(&vec![cycle]).into_inner();
        });
        // items only under the grandchild
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"GRND2345".parse().expect("valid key"))
                .zotero_api_version(3);
            let items = vec![{
                let mut parent = item("DCMT2345", 4, "journalArticle", "Deep Item");
                parent.data.collections = vec!["GRND2345".into()];
                parent
            }];
            then.ok(&items).into_inner().header("Total-Results", "1");
        });
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"STEM2345".parse().expect("valid key"))
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header("Total-Results", "0");
        });
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CHLD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header("Total-Results", "0");
        });
        // item + member-collection fetches
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"DCMT2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&{
                let mut parent = item("DCMT2345", 4, "journalArticle", "Deep Item");
                parent.data.collections = vec!["GRND2345".into()];
                parent
            })
            .into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"GRND2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection("GRND2345", "Grandchild", Some("CHLD2345"))).into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CHLD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection("CHLD2345", "Child Collection", Some("STEM2345"))).into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"STEM2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&root).into_inner();
        });

        let service = local_service(&server);
        let resolved = service
            .resolve_collection_parents(&["STEM2345".to_owned()])
            .await
            .expect("traversal succeeds through the cycle");
        assert_eq!(resolved.len(), 1, "the descendant item resolves exactly once");
        assert_eq!(resolved[0].key, "DCMT2345");
        let collections = &resolved[0].payload.collections;
        assert_eq!(collections.len(), 1);
        assert_eq!(
            collections[0].path, "Root Collection / Child Collection / Grandchild",
            "membership path spans the full ancestor chain"
        );
    }

    #[tokio::test]
    async fn subcollection_listing_paginates_before_traversal() {
        let server = httpmock::MockServer::start();
        // The first child page fills the traversal limit exactly; the deep
        // item hangs under a child that arrives only on the SECOND page, so
        // reaching it proves ordinary pagination ran before traversal.
        let page1: Vec<types::Collection> = (0..u64::from(PAGE_LIMIT))
            .map(|i| collection(&canonical_test_key(i as usize + 1), &format!("Child {i}"), Some("TRUNK234")))
            .collect();
        let deep_child_key = canonical_test_key(u64::from(PAGE_LIMIT) as usize + 1);
        let page2 = vec![collection(&deep_child_key, "Deep Child", Some("TRUNK234"))];
        let page1_mock = server.list_subcollections(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"TRUNK234".parse().expect("valid key"))
                .start(0)
                .zotero_api_version(3);
            then.ok(&page1).into_inner();
        });
        let page2_mock = server.list_subcollections(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"TRUNK234".parse().expect("valid key"))
                .start(u64::from(PAGE_LIMIT))
                .zotero_api_version(3);
            then.ok(&page2).into_inner();
        });
        let mut deep_item = item("DEEP2234", 5, "journalArticle", "Deep Item");
        deep_item.data.collections = vec![deep_child_key.clone()];
        let deep_item = deep_item;
        // Definition order matters: the first matching mock serves, so the
        // deep child's items mock precedes the empty catch-all below.
        server.list_collection_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&deep_child_key.parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&vec![deep_item.clone()]).into_inner().header("Total-Results", "1");
        });
        // Deep child collections have no children of their own; a catch-all
        // mock covers the per-child subcollection lookups after the ordered
        // TRUNK pages above.
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path_matches(regex::Regex::new("^/[^/]+/[^/]+/collections/[A-Z2-9]{8}/collections$").expect("regex"));
            then.status(200).json_body(serde_json::json!([]));
        });
        // Every reached collection contributes its directly associated items;
        // only the deep child holds one.
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path_matches(regex::Regex::new("^/users/0/collections/[A-Z2-9]{8}/items$").expect("regex"));
            then.status(200).json_body(serde_json::json!([])).header("Total-Results", "0");
        });
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"DEEP2234".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&deep_item).into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&deep_child_key.parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection(&deep_child_key, "Deep Child", Some("TRUNK234"))).into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"TRUNK234".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection("TRUNK234", "Root Collection", None)).into_inner();
        });

        let service = local_service(&server);
        let resolved = service
            .resolve_collection_parents(&["TRUNK234".to_owned()])
            .await
            .expect("traversal resolves across both subcollection pages");
        page1_mock.assert();
        page2_mock.assert();
        assert_eq!(resolved.len(), 1, "the deep item resolves exactly once");
        assert_eq!(resolved[0].key, "DEEP2234");
        let collections = &resolved[0].payload.collections;
        assert_eq!(collections.len(), 1);
        assert_eq!(collections[0].path, "Root Collection / Deep Child");
    }

    fn collection(key: &str, name: &str, parent: Option<&str>) -> types::Collection {
        types::Collection {
            data: types::CollectionData {
                key: Some(key.into()),
                name: name.into(),
                parent_collection: parent.map(|parent| types::CollectionDataParentCollection::String(parent.into())),
                version: Some(3),
                ..Default::default()
            },
            key: key.into(),
            version: 3,
            ..Default::default()
        }
    }

    /// Canonical 8-character key for a test index, base-32 encoded over the
    /// Zotero key alphabet (which excludes `0`, `1`, and `O`) so keys stay
    /// resolvable by the generated SDK key types.
    fn canonical_test_key(mut n: usize) -> String {
        const ALPHABET: &[u8] = b"23456789ABCDEFGHIJKLMNPQRSTUVWXYZ";
        let mut key = String::with_capacity(8);
        for _ in 0..8 {
            key.push(ALPHABET[n % ALPHABET.len()] as char);
            n /= ALPHABET.len();
        }
        key
    }

    #[tokio::test]
    async fn reconciliation_reads_versions_deleted_and_captures_stability() {
        let server = httpmock::MockServer::start();
        // item versions map (one page, short)
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1")
                .body(r#"{"DCMT2345": 6, "ITEM0002": 7}"#);
        });
        // collection versions map (one page, short)
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/collections")
                .query_param("since", "5")
                .query_param("format", "versions");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1")
                .body(r#"{"CLCT2345": 8}"#);
        });
        // deleted: typed generated op
        server.get_deleted(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
            let deleted = types::DeletedResponse {
                collections: vec!["GONE0001".into()],
                items: vec!["GONE2345".into()],
                searches: Vec::new(),
                tags: Vec::new(),
            };
            then.ok(&deleted)
                .into_inner()
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1");
        });

        let service = local_service(&server);
        let observations = service.read_reconciliation(5).await.expect("reconciliation reads succeed");
        assert_eq!(observations.changed_item_versions.len(), 2);
        assert_eq!(observations.changed_collection_versions.len(), 1);
        assert_eq!(observations.deleted.items, vec!["GONE2345".to_owned()]);
        assert_eq!(observations.deleted.collections, vec!["GONE0001".to_owned()]);
        assert!(!observations.versions.is_unstable(), "all three responses agree on version 9");
        assert_eq!(observations.versions.stable_candidate(), Some(9));
        assert_eq!(observations.server_id, Some(ServerId("local-server-1".to_owned())));
        assert!(observations.server_id_stable, "every response reports the same present server identity");
        assert_eq!(observations.stable_candidate(), Some(9), "the combined cursor gate accepts a fully stable pass");
    }

    #[tokio::test]
    async fn local_file_probe_classifies_redirects_and_missing_files() {
        let server = httpmock::MockServer::start();
        // A REAL existing local file: the probe validates existence outside
        // the async worker before returning a local-stored source.
        let existing = tempfile::NamedTempFile::new().expect("temp file");
        let existing_path = existing.path().to_owned();
        let file_url = url::Url::from_file_path(&existing_path).expect("file url").as_str().to_owned();
        let file_mock = server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/ATTACH34/file");
            then.status(302).header("Location", file_url.clone());
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/GONE2345/file");
            then.status(404);
        });

        let service = local_service(&server);
        let path = service.probe_local_attachment_path("ATTACH34").await;
        file_mock.assert();
        let path = path.expect("redirect resolves to a local path");
        assert_eq!(path, existing_path, "the redirect resolves to the existing file");
        let outcome = service.probe_local_attachment_path("GONE2345").await.expect_err("404 is missing bytes");
        assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
    }

    #[tokio::test]
    async fn local_file_probe_reports_missing_bytes_when_redirect_target_cannot_be_opened() {
        let server = httpmock::MockServer::start();
        // The redirect target exists but is not openable (mode 000):
        // `is_file()` alone would pass, while a real open(2) proves whether
        // this process can actually read the bytes.
        let unreadable = tempfile::NamedTempFile::new().expect("temp file");
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(unreadable.path()).expect("temp file metadata").permissions();
        permissions.set_mode(0o0);
        std::fs::set_permissions(unreadable.path(), permissions).expect("chmod 000");
        let file_url = url::Url::from_file_path(unreadable.path()).expect("file url").as_str().to_owned();
        server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/LOCKD123/file");
            then.status(302).header("Location", file_url.clone());
        });

        let service = local_service(&server);
        let outcome = service
            .probe_local_attachment_path("LOCKD123")
            .await
            .expect_err("an unreadable redirect target has no readable bytes");
        assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
    }

    #[tokio::test]
    async fn local_probe_classifies_a_dangling_redirect_as_missing_bytes() {
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/DANGL01/file");
            then.status(302).header("Location", "file:///definitely/not/present/paper.pdf");
        });
        let service = local_service(&server);
        let outcome = service
            .probe_local_attachment_path("DANGL01")
            .await
            .expect_err("a redirect to a nonexistent file is missing bytes");
        assert!(matches!(outcome, SourceOutcome::MissingBytes { .. }));
    }

    #[tokio::test]
    async fn attachment_target_resolution_verifies_parent_item_and_pdf_type() {
        let server = httpmock::MockServer::start();
        let parent = item("PARENTAB", 3, "journalArticle", "A paper");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&parent).into_inner();
        });
        let children = vec![
            attachment("BADPDF23", "PARENTAB", "text/html"),
            attachment("WRNG2345", "PARENTXY", "application/pdf"),
            attachment("TARGET34", "PARENTAB", "application/pdf"),
        ];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&children).into_inner();
        });
        let stored = tempfile::NamedTempFile::new().expect("temp file");
        let stored_path = stored.path().to_owned();
        let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
        server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(302).header("Location", stored_url.clone());
        });

        let service = local_service(&server);
        let resolved_parent =
            service.resolve_parent_item(&ItemSelector::Key("PARENTAB".to_owned())).await.expect("parent resolves");
        let library =
            crate::zotero::indexing_source::LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 0);
        let target = service
            .resolve_indexing_attachment(library, &resolved_parent)
            .await
            .expect("one compatible PDF attachment resolves");
        assert_eq!(target.key, "TARGET34");
        assert_eq!(target.parent_key, "PARENTAB");
        assert!(target.media.is_pdf_extraction_target());
        assert_eq!(target.source.kind(), "local-stored", "the local redirect resolves to a local-stored source");
    }

    #[tokio::test]
    async fn attachment_first_resolution_pins_the_selected_child() {
        let server = httpmock::MockServer::start();
        let parent = item("PARENTAB", 3, "journalArticle", "A paper");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&parent).into_inner();
        });
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"TARGET34".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&attachment("TARGET34", "PARENTAB", "application/pdf")).into_inner();
        });
        // Two compatible PDF attachments: ordinary key-sorted selection would
        // be ambiguous, so without the attachment-first marker this run could
        // not resolve at all.
        let children = vec![
            attachment("TARGET34", "PARENTAB", "application/pdf"),
            attachment("AAAAPDF3", "PARENTAB", "application/pdf"),
        ];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&children).into_inner();
        });
        let stored = tempfile::NamedTempFile::new().expect("temp file");
        let stored_path = stored.path().to_owned();
        let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
        server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(302).header("Location", stored_url.clone());
        });

        let service = local_service(&server);
        // The parent is entered through an attachment whose `parentItem`
        // names it: the resolver must remember exactly that child.
        let resolved_parent = service
            .resolve_parent_item(&ItemSelector::Key("TARGET34".to_owned()))
            .await
            .expect("the attachment resolves through its parent");
        assert_eq!(resolved_parent.selected_attachment_key.as_deref(), Some("TARGET34"));

        let library = LibraryIdentity::new(LibraryType::Users, 0);
        let target = service
            .resolve_indexing_attachment(library, &resolved_parent)
            .await
            .expect("the pinned attachment resolves without ambiguity");
        assert_eq!(target.key, "TARGET34", "the attachment-first child is pinned");
    }

    #[tokio::test]
    async fn attachment_first_selected_known_non_pdf_child_is_confirmed_incompatible() {
        let server = httpmock::MockServer::start();
        let parent = item("PARENTAB", 3, "journalArticle", "A paper");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&parent).into_inner();
        });
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"DECAY234".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&attachment("DECAY234", "PARENTAB", "text/html")).into_inner();
        });
        let children = vec![
            attachment("TARGET34", "PARENTAB", "application/pdf"),
            attachment("DECAY234", "PARENTAB", "text/html"),
        ];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&children).into_inner();
        });

        let service = local_service(&server);
        let resolved_parent = service
            .resolve_parent_item(&ItemSelector::Key("DECAY234".to_owned()))
            .await
            .expect("an incompatible attachment still resolves its parent");
        let library = LibraryIdentity::new(LibraryType::Users, 0);
        let error = service
            .resolve_indexing_attachment(library, &resolved_parent)
            .await
            .expect_err("the pinned child no longer satisfies the compatibility contract");
        match error {
            IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::ConfirmedIncompatibleAttachment {
                    reason,
                },
            } => assert!(reason.contains("DECAY234"), "the reason names the pin: {reason}"),
            other => panic!("expected a positive known non-PDF outcome, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn attachment_first_selected_absent_child_does_not_fall_back_to_sibling() {
        let server = httpmock::MockServer::start();
        let parent = item("PARENTAB", 3, "journalArticle", "A paper");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&parent).into_inner();
        });
        // The pin resolves through its parent, but the fresh child list does
        // not contain it. Its 404/departure cannot select a sibling.
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ZZZZZZZZ".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&attachment("ZZZZZZZZ", "PARENTAB", "application/pdf")).into_inner();
        });
        let children = vec![attachment("TARGET34", "PARENTAB", "application/pdf")];
        server.list_item_children(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"PARENTAB".parse().expect("valid key"))
                .item_type("attachment")
                .zotero_api_version(3);
            then.ok(&children).into_inner();
        });
        let stored = tempfile::NamedTempFile::new().expect("temp file");
        let stored_path = stored.path().to_owned();
        let stored_url = url::Url::from_file_path(&stored_path).expect("file url").as_str().to_owned();
        let sibling_file = server.mock(move |when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items/TARGET34/file");
            then.status(302).header("Location", stored_url.clone());
        });

        let service = local_service(&server);
        let resolved_parent = service
            .resolve_parent_item(&ItemSelector::Key("ZZZZZZZZ".to_owned()))
            .await
            .expect("the parent resolves even from a vanished attachment key");
        assert_eq!(resolved_parent.selected_attachment_key.as_deref(), Some("ZZZZZZZZ"));

        let library = LibraryIdentity::new(LibraryType::Users, 0);
        let error = service
            .resolve_indexing_attachment(library, &resolved_parent)
            .await
            .expect_err("a vanished pin remains an explicit target outcome");
        match error {
            IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::RetryablyUnavailable {
                    reason,
                },
            } => assert!(reason.contains("ZZZZZZZZ"), "the outcome names the pinned key: {reason}"),
            other => panic!("expected a retryable pinned-key outcome, got {other:?}"),
        }
        sibling_file.assert_calls(0);
    }

    #[tokio::test]
    async fn reconciliation_is_unstable_when_headers_are_missing_or_mixed() {
        let server = httpmock::MockServer::start();
        // item versions: page one fills PAGE_LIMIT (100) so the loop pages
        // on; page two omits Last-Modified-Version entirely.
        let page_one = server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1")
                .query_param("start", "0");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1")
                .body(versions_page_body(100));
        });
        let page_two = server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1")
                .query_param("start", "100");
            then.status(200).body(r#"{}"#);
        });
        // collections + deleted report version 9 with the same server ID so
        // ONLY the second item page causes the instability.
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/collections")
                .query_param("since", "5")
                .query_param("format", "versions");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1")
                .body(r#"{}"#);
        });
        server.get_deleted(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
            let deleted = types::DeletedResponse::default();
            then.ok(&deleted)
                .into_inner()
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1");
        });

        let service = local_service(&server);
        let observations = service.read_reconciliation(5).await.expect("reads succeed");
        page_one.assert();
        page_two.assert();
        assert_eq!(observations.changed_item_versions.len(), 100, "both item pages are consumed");
        assert!(
            observations.versions.is_unstable(),
            "a page without Last-Modified-Version must mark the pass unstable"
        );
        assert!(observations.versions.stable_candidate().is_none());
        assert!(observations.stable_candidate().is_none(), "the combined cursor gate must refuse an unstable pass");
    }

    #[tokio::test]
    async fn reconciliation_is_unstable_when_the_only_page_omits_the_version_header() {
        let server = httpmock::MockServer::start();
        // One short item page without Last-Modified-Version: stability never
        // depends on paging depth.
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1");
            then.status(200).body(r#"{"ITEM2345": 6}"#);
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/collections")
                .query_param("since", "5")
                .query_param("format", "versions");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{}"#);
        });
        server.get_deleted(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
            then.ok(&types::DeletedResponse::default()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
        });

        let service = local_service(&server);
        let observations = service.read_reconciliation(5).await.expect("reads succeed");
        assert!(observations.versions.is_unstable());
        assert!(observations.stable_candidate().is_none());
    }

    #[tokio::test]
    async fn reconciliation_marks_mixed_server_ids_unstable_for_the_local_partition() {
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1")
                .body(r#"{"ITEM2345": 6}"#);
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/collections")
                .query_param("since", "5")
                .query_param("format", "versions");
            then.status(200)
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-2")
                .body(r#"{}"#);
        });
        server.get_deleted(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
            then.ok(&types::DeletedResponse::default())
                .into_inner()
                .header(LAST_MODIFIED_VERSION_HEADER, "9")
                .header("Zotero-Server-ID", "local-server-1");
        });

        let service = local_service(&server);
        let observations = service.read_reconciliation(5).await.expect("reads succeed");
        assert!(!observations.versions.is_unstable(), "versions agree on 9");
        assert!(!observations.server_id_stable, "differing server identities mark the local partition unstable");
        assert!(observations.stable_candidate().is_none(), "the combined gate refuses a partition identity change");
    }

    #[tokio::test]
    async fn reconciliation_marks_a_local_pass_without_server_ids_unusable() {
        let server = httpmock::MockServer::start();
        // No response carries Zotero-Server-ID: a local cursor SHALL include
        // the server ID, so this pass must not yield a usable candidate.
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/items")
                .query_param("since", "5")
                .query_param("format", "versions")
                .query_param("includeTrashed", "1");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{"ITEM2345": 6}"#);
        });
        server.mock(|when, then| {
            when.method(httpmock::Method::GET)
                .path("/users/0/collections")
                .query_param("since", "5")
                .query_param("format", "versions");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "9").body(r#"{}"#);
        });
        server.get_deleted(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).since(5).zotero_api_version(3);
            then.ok(&types::DeletedResponse::default()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
        });

        let service = local_service(&server);
        let observations = service.read_reconciliation(5).await.expect("reads succeed");
        assert_eq!(observations.versions.stable_candidate(), Some(9));
        assert!(observations.server_id.is_none());
        assert!(!observations.server_id_stable, "an all-absent local server identity is not a usable partition");
        assert!(observations.stable_candidate().is_none());
    }

    #[test]
    fn version_observations_require_all_present_and_equal() {
        let mut versions = super::VersionObservations::default();
        assert_eq!(versions.stable_candidate(), None, "no observations, no candidate");
        assert!(!versions.is_unstable(), "an empty pass is not unstable");

        versions.observe(Some(7));
        versions.observe(Some(7));
        assert_eq!(versions.stable_candidate(), Some(7));
        assert!(!versions.is_unstable());

        versions.observe(None);
        assert_eq!(versions.stable_candidate(), None, "a missing observation is instability");
        assert!(versions.is_unstable());

        let mut disagree = super::VersionObservations::default();
        disagree.observe(Some(7));
        disagree.observe(Some(8));
        assert_eq!(disagree.stable_candidate(), None);
        assert!(disagree.is_unstable());
    }

    #[tokio::test]
    async fn ancestor_cycles_terminate_and_omit_incomplete_memberships() {
        let server = httpmock::MockServer::start();
        // A <-> B malformed parent cycle: the item's member collection A
        // resolves, but the root-to-leaf path stays partial.
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CYCLAA23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection("CYCLAA23", "Cycle A", Some("CYCLBB23"))).into_inner();
        });
        server.get_collection(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .collection_key(&"CYCLBB23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&collection("CYCLBB23", "Cycle B", Some("CYCLAA23"))).into_inner();
        });
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"CYCLIT23".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&{
                let mut parent = item("CYCLIT23", 2, "journalArticle", "Cycled Item");
                parent.data.collections = vec!["CYCLAA23".into()];
                parent
            })
            .into_inner();
        });

        let service = local_service(&server);
        let resolved = service
            .resolve_parent_item(&ItemSelector::Key("CYCLIT23".to_owned()))
            .await
            .expect("resolution terminates despite the ancestor cycle");
        let collections = &resolved.payload.collections;
        assert!(collections.is_empty(), "a cycle cannot be presented as a complete membership path");
    }

    #[tokio::test]
    async fn changed_item_projection_uses_generated_curated_records() {
        let server = httpmock::MockServer::start();
        let service = local_service(&server);
        let mut nodes = BTreeMap::new();
        let regular = item("CURN2345", 11, "journalArticle", "Curated");
        let changed = service.curate_changed_item(regular, &mut nodes).await.expect("regular item projection");
        assert_eq!(changed.key, "CURN2345");
        assert_eq!(changed.item_type, "journalArticle");
        assert!(changed.payload.is_some());
        assert!(changed.attachment.is_none());
        assert_eq!(changed.payload.as_ref().and_then(|payload| payload.title.as_deref()), Some("Curated"));

        let changed_attachment = service
            .curate_changed_item(attachment("ATCH2345", "PRNT2345", "application/pdf"), &mut nodes)
            .await
            .expect("attachment projection");
        assert!(changed_attachment.payload.is_none());
        let metadata = changed_attachment.attachment.expect("attachment metadata");
        assert_eq!(metadata.payload.content_type.as_deref(), Some("application/pdf"));
        assert_eq!(metadata.payload.link_mode.as_deref(), Some("imported_file"));
    }

    #[tokio::test]
    async fn batched_item_fetch_groups_keys_by_fifty() {
        let server = httpmock::MockServer::start();
        let batch_mock = server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/users/0/items").query_param_exists("itemKey");
            then.status(200).header(LAST_MODIFIED_VERSION_HEADER, "1").body("[]");
        });

        const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRST";
        let keys: Vec<String> = (0..60)
            .map(|index| {
                let first = ALPHABET[index / ALPHABET.len()];
                let second = ALPHABET[index % ALPHABET.len()];
                format!("KY{}{}2345", first as char, second as char)
            })
            .collect();
        let service = local_service(&server);
        let _ = service.fetch_changed_items(&keys).await.expect("batched fetch succeeds");
        assert_eq!(batch_mock.calls(), 2, "60 keys split into 50+10 batches");
    }
}
