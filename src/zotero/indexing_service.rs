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
use crate::zotero::transport::{extract_version, server_id_from};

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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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

use crate::zotero::transport::ZoteroApiError;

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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
        let lt = types::LibraryType::from(self.library_type);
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
mod tests;
