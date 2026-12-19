//! SDK-backed indexing-source reads for semantic orchestration
//! (`zotero-indexing-source-contract`).
//!
//! This module is the Phase-2 Zotero adapter between the generated SDK and
//! the curated indexing-source records in [`crate::zotero::indexing_source`].
//! It owns:
//!
//! - key, citation key and exact normalized title parent resolution
//!   (including ambiguity classification with disambiguators),
//! - batched target reads: the whole library and collections from listings
//!   that carry each parent's child attachments, item keys in `itemKey`
//!   batches, and unpaged local listings,
//! - collection-tree traversal from one collection listing with a visited
//!   collection key set,
//! - parent/attachment relationship verification against typed
//!   `parentItem`/`contentType` metadata (never filename suffixes),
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
//! Resolved parents and attachments carry the item `data` as JSON (with the
//! envelope `key` and `version` merged in) so the semantic capability can
//! project payloads from a constant field allowlist.

use std::collections::{HashSet, VecDeque};
use std::convert::TryInto;
use std::future::Future;
use std::path::PathBuf;
use std::sync::OnceLock;

use futures::StreamExt;
use thiserror::Error;

use crate::zotero::client::{RequestClass, Source};
use crate::zotero::contracts::{ReadError, map_progenitor_error};
use crate::zotero::driver::{ReadCapable, TransportClient};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{
    AttachmentMediaType, AttachmentSource, ItemSelector, LibraryIdentity, ObjectVersion, ObservationSource,
    PrefetchedAttachments, ResolvedAttachmentMetadata, ResolvedAttachmentTarget, ResolvedParentItem, ServerId,
    SourceOutcome, TitleDisambiguator, TitleSelector, ZoteroObservationIdentity, is_canonical_attachment_key,
};
use crate::zotero::service::ZoteroService;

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
    /// The citation key belongs to more than one top-level item.
    #[error("ambiguous citation key {citation_key:?}: {} items match: {candidates}", candidates.0.len())]
    AmbiguousCitationKey {
        citation_key: String,
        candidates: Candidates,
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

/// The items an ambiguous selector matched, shown one `; `-separated disambiguator each.
#[derive(Debug)]
pub(crate) struct Candidates(pub(crate) Vec<TitleDisambiguator>);

impl std::fmt::Display for Candidates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, candidate) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{candidate}")?;
        }
        Ok(())
    }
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

/// Page size for paginated reads. Zotero's `format=versions` responses are
/// exempt from the ordinary 100-result maximum, but a bounded page keeps
/// memory predictable and every loop uniform.
const PAGE_LIMIT: u32 = 100;

/// Most item keys one `itemKey` read may name (the web API's maximum).
const ITEM_KEY_BATCH: usize = 50;

/// One item key and the parent it resolved to.
pub(crate) type ParentKeyResolution = (String, Result<ResolvedParentItem, IndexingSourceError>);

/// Child attachments of a listing by parent key, each with the server identity of its response.
type ChildListing = std::collections::HashMap<String, Vec<(types::Item, Option<ServerId>)>>;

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
    /// Resolves one parent item by canonical key, citation key or exact normalized title.
    async fn resolve_parent_item(&self, selector: &ItemSelector) -> Result<ResolvedParentItem, IndexingSourceError>;

    /// Resolves a collection key or exact name (a key wins) and traverses its descendants.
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
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError>;

    /// Resolves parents by canonical item key with batched `itemKey` reads, in key order. A
    /// key the library does not hold resolves to the same 404 read error a single read gives.
    async fn resolve_parent_keys(&self, keys: &[String]) -> Result<Vec<ParentKeyResolution>, IndexingSourceError>;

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
            ItemSelector::CitationKeyOrTitle(value) => match self.resolve_parent_by_citation_key(value).await {
                Err(IndexingSourceError::ParentNotFound) => self.resolve_parent_by_title(value).await,
                resolved => resolved,
            },
        }
    }

    async fn resolve_collection_parents_by_name(
        &self,
        name: &str,
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let collections = self.list_all_collections(false).await?;
        // A collection key wins over a name, so the `collections` keys of `item list --json`
        // can be passed back.
        if let Some(collection) = collections.iter().find(|item| item.key == name) {
            let root = collection.key.clone();
            return self.collection_parents_in(&collections, std::slice::from_ref(&root)).await;
        }
        let mut matches: Vec<_> = collections.iter().filter(|item| item.data.name == name).collect();
        matches.sort_by(|left, right| left.key.cmp(&right.key));
        match matches.as_slice() {
            [] => Err(IndexingSourceError::CollectionNotFound(name.to_owned())),
            [collection] => {
                let root = collection.key.clone();
                self.collection_parents_in(&collections, std::slice::from_ref(&root)).await
            }
            _ => Err(IndexingSourceError::AmbiguousCollection {
                name: name.to_owned(),
                candidates: matches.into_iter().map(|collection| collection.key.clone()).collect(),
            }),
        }
    }

    async fn resolve_all_parent_items(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let mut items = Vec::new();
        paged(
            PageEnd::TotalOrShort,
            limit,
            |start| async move {
                let sdk = self.gateway().sdk().clone();
                let library_id = self.library_id;
                let rv = self
                    .gateway()
                    .execute(RequestClass::get(), move || {
                        let sdk = sdk.clone();
                        async move {
                            let request = sdk
                                .list_items()
                                .library_type(lt)
                                .library_id(library_id)
                                .start(start)
                                .zotero_api_version(3);
                            match limit {
                                Some(limit) => request.limit(limit),
                                None => request,
                            }
                            .send()
                            .await
                        }
                    })
                    .await
                    .map_err(map_progenitor_error)?;
                let versioned = ZoteroService::<TClient>::versioned(rv);
                let page = match versioned.data {
                    types::ItemsResponse::ItemArray(page) => page,
                    types::ItemsResponse::VersionMap(_) => {
                        return Err(IndexingSourceError::Decode(
                            "all-parent listing unexpectedly returned a versions map".to_owned(),
                        ));
                    }
                };
                Ok(Page {
                    len: page.len() as u64,
                    total: versioned.total_results,
                    data: (page, versioned.server_id),
                })
            },
            |(page, server_id)| {
                items.extend(page.into_iter().map(|item| (item, server_id.clone())));
                Ok(())
            },
        )
        .await?;

        // `/items` lists every item, children included: top-level items are the parents and
        // child attachments are kept for their parent. Keep the explicit checks so malformed or
        // unusual responses cannot turn notes or children into indexing parents.
        let (members, mut children) = split_listing(items);
        let mut parents = Vec::with_capacity(members.len());
        for (item, server_id) in members {
            // Standalone attachments are targets themselves, but only PDFs.
            if item.data.item_type == "attachment"
                && !AttachmentMediaType::from_declared(item.data.content_type.as_deref()).is_pdf_extraction_target()
            {
                continue;
            }
            let attachments = children.remove(&item.key).unwrap_or_default();
            parents.push(self.curate_listed_parent(item, server_id, attachments)?);
        }
        Ok(parents)
    }

    async fn resolve_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError> {
        let prefetched = parent
            .prefetched_from(observation_source(self.gateway().source))
            .map(|prefetched| decode_prefetched(&prefetched.items))
            .transpose()?;
        if parent.is_standalone_attachment() {
            let (item, server_id) =
                match prefetched.and_then(|items| items.into_iter().find(|(item, _)| item.key == parent.key)) {
                    Some(listed) => listed,
                    None => {
                        let versioned = self.get_item(&parent.key).await?;
                        (versioned.data, versioned.server_id)
                    }
                };
            return Ok(vec![AttachmentMetadataResolution {
                key: item.key.clone(),
                result: self.curate_attachment_metadata(library, parent, &item, server_id),
            }]);
        }
        let mut children = match prefetched {
            Some(children) => children,
            None => {
                let (children, server_id) = self.list_attachment_children(parent.key.as_str()).await?;
                children.into_iter().map(|child| (child, server_id.clone())).collect()
            }
        };

        if let Some(selected) = parent.selected_attachment_key.as_deref() {
            let Some((child, server_id)) = children.into_iter().find(|(item, _)| item.key == selected) else {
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

        children.sort_by(|(left, _), (right, _)| left.key.cmp(&right.key));
        let mut resolutions = Vec::new();
        for (child, server_id) in children {
            let key = child.key.clone();
            let result = self.curate_attachment_metadata(library, parent, &child, server_id);
            resolutions.push(AttachmentMetadataResolution {
                key,
                result,
            });
        }
        Ok(resolutions)
    }

    async fn resolve_attachment_bytes(
        &self,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
        let link_mode = metadata.link_mode();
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
                filename: metadata.filename().map(str::to_owned),
                content_type: metadata.content_type().map(str::to_owned),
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
        Ok(ResolvedAttachmentTarget::from_metadata(metadata, source))
    }

    async fn resolve_parent_keys(&self, keys: &[String]) -> Result<Vec<ParentKeyResolution>, IndexingSourceError> {
        let mut found = self.items_by_key(keys).await?;
        let mut parent_keys = Vec::new();
        for key in keys {
            if let Some((item, _)) = found.get(key)
                && let Ok(Some(parent_key)) = attachment_parent_key(item)
                && !found.contains_key(&parent_key)
            {
                parent_keys.push(parent_key);
            }
        }
        parent_keys.sort();
        parent_keys.dedup();
        let parents = self.items_by_key(&parent_keys).await?;
        found.extend(parents);
        Ok(keys
            .iter()
            .map(|key| {
                let result = match found.get(key) {
                    None => Err(item_not_found(key)),
                    Some((item, server_id)) => match attachment_parent_key(item) {
                        Err(error) => Err(error),
                        Ok(None) => self.curate_parent_with(item.clone(), server_id.clone(), None),
                        Ok(Some(parent_key)) => match found.get(&parent_key) {
                            None => Err(item_not_found(&parent_key)),
                            Some(parent) => {
                                self.curate_parent_with(item.clone(), server_id.clone(), Some(parent.clone()))
                            }
                        },
                    },
                };
                (key.clone(), result)
            })
            .collect())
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
}

use crate::zotero::transport::ZoteroApiError;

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
        let limit = self.listing_limit();
        let item_key: types::ListItemChildrenItemKey = parent_key
            .try_into()
            .map_err(|_| IndexingSourceError::Decode(format!("invalid parent item key {parent_key}")))?;
        let mut children = Vec::new();
        let mut observed_server_id = None;
        paged(
            PageEnd::TotalOrShort,
            limit,
            |start| {
                let item_key = item_key.clone();
                async move {
                    let sdk = self.gateway().sdk().clone();
                    let library_id = self.library_id;
                    let rv = self
                        .gateway()
                        .execute(RequestClass::get(), move || {
                            let sdk = sdk.clone();
                            let item_key = item_key.clone();
                            async move {
                                let request = sdk
                                    .list_item_children()
                                    .library_type(lt)
                                    .library_id(library_id)
                                    .item_key(item_key)
                                    .item_type("attachment")
                                    .start(start)
                                    .zotero_api_version(3);
                                match limit {
                                    Some(limit) => request.limit(limit),
                                    None => request,
                                }
                                .send()
                                .await
                            }
                        })
                        .await
                        .map_err(map_progenitor_error)?;
                    let versioned = ZoteroService::<TClient>::versioned(rv);
                    Ok(Page {
                        len: versioned.data.len() as u64,
                        total: versioned.total_results,
                        data: (versioned.data, versioned.server_id),
                    })
                }
            },
            |(page, server_id)| {
                match &observed_server_id {
                    Some(expected) if expected != &server_id => {
                        return Err(IndexingSourceError::SourceUnavailable {
                            outcome: SourceOutcome::RetryablyUnavailable {
                                reason: "Zotero server identity changed during attachment-child pagination".to_owned(),
                            },
                        });
                    }
                    None => observed_server_id = Some(server_id),
                    _ => {}
                }
                children.extend(page);
                Ok(())
            },
        )
        .await?;
        Ok((children, observed_server_id.flatten()))
    }

    /// Reads every collection page (for exact-name selector resolution and the collection tree);
    /// trashed collections only with `include_trashed`.
    pub(crate) async fn list_all_collections(
        &self,
        include_trashed: bool,
    ) -> Result<Vec<types::Collection>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let mut collections = Vec::new();
        paged(
            PageEnd::TotalOrShort,
            limit,
            |start| async move {
                let sdk = self.gateway().sdk().clone();
                let library_id = self.library_id;
                let rv = self
                    .gateway()
                    .execute(RequestClass::get(), move || {
                        let sdk = sdk.clone();
                        async move {
                            let request = sdk
                                .list_collections()
                                .library_type(lt)
                                .library_id(library_id)
                                .start(start)
                                .zotero_api_version(3);
                            let request = if include_trashed {
                                request.include_trashed(1i64)
                            } else {
                                request
                            };
                            match limit {
                                Some(limit) => request.limit(limit),
                                None => request,
                            }
                            .send()
                            .await
                        }
                    })
                    .await
                    .map_err(map_progenitor_error)?;
                let versioned = ZoteroService::<TClient>::versioned_collections(rv)?;
                Ok(Page {
                    len: versioned.data.len() as u64,
                    total: versioned.total_results,
                    data: versioned.data,
                })
            },
            |page| {
                collections.extend(page);
                Ok(())
            },
        )
        .await?;
        Ok(collections)
    }

    /// Curates one compatible child attachment without touching its bytes.
    fn curate_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
        item: &types::Item,
        server_id: Option<ServerId>,
    ) -> Result<ResolvedAttachmentMetadata, IndexingSourceError> {
        check_envelope(item)?;
        if item.data.item_type != "attachment" {
            return Err(IndexingSourceError::SourceUnavailable {
                outcome: SourceOutcome::IncompatibleAttachment {
                    reason: format!("item {} is no longer an attachment", item.key),
                },
            });
        }
        if parent.is_standalone_attachment() {
            if item.key != parent.key || item.data.parent_item.is_some() {
                return Err(IndexingSourceError::SourceUnavailable {
                    outcome: SourceOutcome::IncompatibleAttachment {
                        reason: format!("attachment {} is no longer standalone", parent.key),
                    },
                });
            }
        } else {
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
                    outcome: SourceOutcome::IncompatibleAttachment {
                        reason: format!("attachment {} no longer belongs to parent {}", item.key, parent.key),
                    },
                });
            }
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
                outcome: SourceOutcome::IncompatibleAttachment {
                    reason: format!("attachment {} has known non-PDF contentType {typed_media}", item.key),
                },
            });
        }
        let data = item_data_json(item)?;
        let version = ObjectVersion(item.version);
        ResolvedAttachmentMetadata::new(
            library,
            item.key.clone(),
            parent.key.clone(),
            version,
            ZoteroObservationIdentity::new(observation_source(self.gateway().source), Some(version), server_id),
            data,
            item.data.md5.as_deref(),
            item.data.mtime.map(|value| value.to_string()).as_deref(),
            None,
        )
        .map_err(|error| IndexingSourceError::Decode(error.to_string()))
    }

    /// Resolves the parent items reachable from `roots` through the collection tree that
    /// `collections` describes, each with the child attachments the collection listings
    /// returned. One item listing per reached collection; no per-item reads.
    async fn collection_parents_in(
        &self,
        collections: &[types::Collection],
        roots: &[String],
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        let mut subcollections: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
        for collection in collections {
            if let Some(types::CollectionDataParentCollection::String(parent)) = &collection.data.parent_collection {
                subcollections.entry(parent.as_str()).or_default().push(collection.key.as_str());
            }
        }
        // 1. Traverse the collection tree breadth-first from every selected root; the visited
        //    set prevents repeated traversal when overlapping roots or malformed cycles expose
        //    a key repeatedly.
        let mut visited: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        for key in roots {
            if visited.insert(key.clone()) {
                queue.push_back(key.clone());
            }
        }
        // 2. Collect the members of every reached collection, deduplicated in stable order,
        //    and the child attachments the listings returned with them.
        let mut members: Vec<(types::Item, Option<ServerId>)> = Vec::new();
        let mut seen_members: HashSet<String> = HashSet::new();
        let mut children: ChildListing = std::collections::HashMap::new();
        while let Some(collection_key) = queue.pop_front() {
            for child in subcollections.get(collection_key.as_str()).into_iter().flatten() {
                if visited.insert((*child).to_owned()) {
                    queue.push_back((*child).to_owned());
                }
            }
            let (listed_members, listed_children) = split_listing(self.collection_items(&collection_key).await?);
            for (item, server_id) in listed_members {
                if seen_members.insert(item.key.clone()) {
                    members.push((item, server_id));
                }
            }
            for (parent, attachments) in listed_children {
                let known = children.entry(parent).or_default();
                for (item, server_id) in attachments {
                    if !known.iter().any(|(listed, _)| listed.key == item.key) {
                        known.push((item, server_id));
                    }
                }
            }
        }

        // 3. Child attachments whose parent no listing returned stand for that parent
        //    (attachment-first), read in one batch.
        let mut orphans: Vec<(types::Item, Option<ServerId>)> = Vec::new();
        for (parent, attachments) in &mut children {
            if !seen_members.contains(parent) {
                orphans.append(attachments);
            }
        }
        orphans.sort_by(|(left, _), (right, _)| left.key.cmp(&right.key));

        // 4. Curate every reached parent once, with its listed attachments.
        let mut resolved = Vec::with_capacity(members.len() + orphans.len());
        for (item, server_id) in members {
            let attachments = children.remove(&item.key).unwrap_or_default();
            resolved.push(self.curate_listed_parent(item, server_id, attachments)?);
        }
        if !orphans.is_empty() {
            let keys: Vec<String> = orphans.iter().map(|(item, _)| item.key.clone()).collect();
            for (_, result) in self.resolve_parent_keys(&keys).await? {
                resolved.push(result?);
            }
        }
        Ok(resolved)
    }

    /// Lists every item of one collection (its members and their child items), following
    /// ordinary pagination.
    async fn collection_items(
        &self,
        collection_key: &str,
    ) -> Result<Vec<(types::Item, Option<ServerId>)>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let key: types::ListCollectionItemsCollectionKey = collection_key
            .try_into()
            .map_err(|_| IndexingSourceError::Decode(format!("invalid collection key {collection_key}")))?;
        let mut items = Vec::new();
        paged(
            PageEnd::TotalOrShort,
            limit,
            |start| {
                let key = key.clone();
                async move {
                    let sdk = self.gateway().sdk().clone();
                    let library_id = self.library_id;
                    let rv = self
                        .gateway()
                        .execute(RequestClass::get(), move || {
                            let sdk = sdk.clone();
                            let key = key.clone();
                            async move {
                                let request = sdk
                                    .list_collection_items()
                                    .library_type(lt)
                                    .library_id(library_id)
                                    .collection_key(key)
                                    .start(start)
                                    .zotero_api_version(3);
                                match limit {
                                    Some(limit) => request.limit(limit),
                                    None => request,
                                }
                                .send()
                                .await
                            }
                        })
                        .await
                        .map_err(map_progenitor_error)?;
                    let versioned = ZoteroService::<TClient>::versioned(rv);
                    Ok(Page {
                        len: versioned.data.len() as u64,
                        total: versioned.total_results,
                        data: (versioned.data, versioned.server_id),
                    })
                }
            },
            |(page, server_id)| {
                items.extend(page.into_iter().map(|item| (item, server_id.clone())));
                Ok(())
            },
        )
        .await?;
        Ok(items)
    }

    /// Reads items by key with `itemKey`, at most [`ITEM_KEY_BATCH`] per request. Keys the
    /// library does not hold are absent from the result.
    async fn items_by_key(
        &self,
        keys: &[String],
    ) -> Result<std::collections::HashMap<String, (types::Item, Option<ServerId>)>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let wanted: HashSet<&str> = keys.iter().map(String::as_str).collect();
        let mut found = std::collections::HashMap::new();
        for batch in keys.chunks(ITEM_KEY_BATCH) {
            let joined = batch.join(",");
            let sdk = self.gateway().sdk().clone();
            let library_id = self.library_id;
            let rv = self
                .gateway()
                .execute(RequestClass::get(), move || {
                    let sdk = sdk.clone();
                    let joined = joined.clone();
                    async move {
                        let request = sdk
                            .list_items()
                            .library_type(lt)
                            .library_id(library_id)
                            .item_key(joined)
                            .zotero_api_version(3);
                        match limit {
                            Some(limit) => request.limit(limit),
                            None => request,
                        }
                        .send()
                        .await
                    }
                })
                .await
                .map_err(map_progenitor_error)?;
            let versioned = ZoteroService::<TClient>::versioned(rv);
            let items = match versioned.data {
                types::ItemsResponse::ItemArray(items) => items,
                types::ItemsResponse::VersionMap(_) => {
                    return Err(IndexingSourceError::Decode(
                        "item-key read unexpectedly returned a versions map".to_owned(),
                    ));
                }
            };
            // The local API also returns children of the requested items; keep only the keys
            // asked for.
            for item in items {
                if wanted.contains(item.key.as_str()) {
                    found.insert(item.key.clone(), (item, versioned.server_id.clone()));
                }
            }
        }
        Ok(found)
    }

    /// Curates one generated item into a resolved parent record. An
    /// attachment item with a present `parentItem` redirects to that parent
    /// (attachment-first resolution); one without is a standalone attachment
    /// that serves as its own parent.
    async fn curate_parent(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let parent = match attachment_parent_key(&item)? {
            Some(parent_key) => {
                let versioned = self.get_item(&parent_key).await?;
                Some((versioned.data, versioned.server_id))
            }
            None => None,
        };
        self.curate_parent_with(item, server_id, parent)
    }

    /// [`Self::curate_parent`] with the parent of an attachment item already read.
    fn curate_parent_with(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
        parent: Option<(types::Item, Option<ServerId>)>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        check_envelope(&item)?;
        if item.data.item_type == "attachment" {
            if let Some((parent, parent_server_id)) = parent {
                check_envelope(&parent)?;
                // Attachment-first: record which attachment pointed at the
                // parent so later attachment resolution pins this child
                // instead of an arbitrary compatible sibling.
                return self.curate_regular_parent(parent, parent_server_id, Some(item.key.clone()));
            }
            // A top-level attachment is its own parent, pinned to itself.
            let key = item.key.clone();
            return self.curate_regular_parent(item, server_id, Some(key));
        }
        self.curate_regular_parent(item, server_id, None)
    }

    /// Curates a top-level item from a listing, carrying the child attachments the listing
    /// returned for it (a standalone attachment carries itself).
    fn curate_listed_parent(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
        attachments: Vec<(types::Item, Option<ServerId>)>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let listed = if item.data.item_type == "attachment" {
            vec![(item.clone(), server_id.clone())]
        } else {
            attachments
        };
        let mut parent = self.curate_parent_with(item, server_id, None)?;
        parent.prefetched = Some(PrefetchedAttachments {
            source: observation_source(self.gateway().source),
            items: listed
                .into_iter()
                .map(|(item, server_id)| {
                    serde_json::to_value(&item)
                        .map(|value| (value, server_id))
                        .map_err(|error| IndexingSourceError::Decode(error.to_string()))
                })
                .collect::<Result<_, _>>()?,
        });
        Ok(parent)
    }

    /// Projects an envelope-checked regular (non-attachment) item into the curated record.
    fn curate_regular_parent(
        &self,
        item: types::Item,
        server_id: Option<ServerId>,
        selected_attachment_key: Option<String>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let data = item_data_json(&item)?;
        let version = ObjectVersion(item.version);
        Ok(ResolvedParentItem::new(
            item.key.clone(),
            version,
            ZoteroObservationIdentity::new(observation_source(self.gateway().source), Some(version), server_id),
            data,
            selected_attachment_key,
        ))
    }

    /// The page limit for listings: none for the local API, which returns a whole listing in
    /// one response, and [`PAGE_LIMIT`] for the web API.
    fn listing_limit(&self) -> Option<std::num::NonZeroU64> {
        match self.gateway().source {
            Source::Local => None,
            Source::Remote => Some(page_limit()),
        }
    }

    /// Every result of a quick search (`q`, in `mode`) and the server identity of the last page,
    /// which labels the curated record's observation.
    async fn quick_search(
        &self,
        query: &str,
        mode: types::ItemSearchMode,
    ) -> Result<(Vec<types::Item>, Option<ServerId>), IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let mut items: Vec<types::Item> = Vec::new();
        let mut final_page_server_id = None;
        paged(
            PageEnd::TotalOrEmpty,
            limit,
            |start| async move {
                let sdk = self.gateway().sdk().clone();
                let library_id = self.library_id;
                let query = query.to_owned();
                let rv = self
                    .gateway()
                    .execute(RequestClass::get(), move || {
                        let sdk = sdk.clone();
                        let query = query.clone();
                        async move {
                            let request = sdk
                                .list_items()
                                .library_type(lt)
                                .library_id(library_id)
                                .q(query)
                                .qmode(mode)
                                .start(start)
                                .zotero_api_version(3);
                            match limit {
                                Some(limit) => request.limit(limit),
                                None => request,
                            }
                            .send()
                            .await
                        }
                    })
                    .await
                    .map_err(map_progenitor_error)?;
                let versioned = ZoteroService::<TClient>::versioned(rv);
                let page = match versioned.data {
                    types::ItemsResponse::ItemArray(items) => items,
                    types::ItemsResponse::VersionMap(_) => {
                        return Err(IndexingSourceError::Decode(
                            "item search read unexpectedly returned a versions map".to_owned(),
                        ));
                    }
                };
                Ok(Page {
                    len: page.len() as u64,
                    total: versioned.total_results,
                    data: (page, versioned.server_id),
                })
            },
            |(page, server_id)| {
                items.extend(page);
                final_page_server_id = server_id;
                Ok(())
            },
        )
        .await?;
        Ok((items, final_page_server_id))
    }

    /// Resolves a parent by exact normalized title: retrieves every result
    /// page of a `titleCreatorYear` search and compares normalized titles,
    /// failing as ambiguous (with disambiguators) or not-found rather than
    /// silently selecting an approximate candidate.
    async fn resolve_parent_by_title(&self, selector: &str) -> Result<ResolvedParentItem, IndexingSourceError> {
        let normalized = TitleSelector::normalize(selector);
        let (items, server_id) =
            self.quick_search(&normalized.normalized, types::ItemSearchMode::TitleCreatorYear).await?;
        let mut matches: Vec<types::Item> = items
            .into_iter()
            .filter(|item| item.data.title.as_deref().is_some_and(|title| normalized.matches(title)))
            .collect();
        match matches.len() {
            0 => Err(IndexingSourceError::ParentNotFound),
            1 => {
                let item = matches.remove(0);
                self.curate_parent(item, server_id).await
            }
            count => Err(IndexingSourceError::AmbiguousTitle {
                selector: normalized.normalized.clone(),
                count,
                candidates: matches.iter().map(disambiguator).collect::<Result<Vec<_>, _>>()?,
            }),
        }
    }

    /// Resolves a parent by citation key: an `everything` quick search for the value, of which
    /// only top-level items whose `citationKey` equals it exactly count (the search also matches
    /// children and other fields containing it). Several matches fail as ambiguous.
    async fn resolve_parent_by_citation_key(
        &self,
        citation_key: &str,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let (items, server_id) = self.quick_search(citation_key, types::ItemSearchMode::Everything).await?;
        let mut matches: Vec<types::Item> = items
            .into_iter()
            .filter(|item| item.data.parent_item.is_none() && item.data.citation_key.as_deref() == Some(citation_key))
            .collect();
        match matches.len() {
            0 => Err(IndexingSourceError::ParentNotFound),
            1 => {
                let item = matches.remove(0);
                self.curate_parent(item, server_id).await
            }
            _ => Err(IndexingSourceError::AmbiguousCitationKey {
                citation_key: citation_key.to_owned(),
                candidates: Candidates(matches.iter().map(disambiguator).collect::<Result<Vec<_>, _>>()?),
            }),
        }
    }
}

/// Maps a gateway transport to an observation source tag.
const fn observation_source(source: Source) -> ObservationSource {
    match source {
        Source::Local => ObservationSource::Local,
        Source::Remote => ObservationSource::Web,
    }
}

/// The builder-typed page limit for list operations.
fn page_limit() -> std::num::NonZeroU64 {
    std::num::NonZeroU64::new(u64::from(PAGE_LIMIT)).unwrap_or(std::num::NonZeroU64::MIN)
}

/// One fetched page: its item count, the `Total-Results` header when reported, and the page data.
struct Page<D> {
    len: u64,
    total: Option<u64>,
    data: D,
}

/// How [`paged`] detects the last page. An empty page always ends the walk.
#[derive(Clone, Copy)]
enum PageEnd {
    /// `Total-Results` when reported, else a page shorter than [`PAGE_LIMIT`].
    TotalOrShort,
    /// `Total-Results` when reported, else only an empty page.
    TotalOrEmpty,
}

/// Walks a paginated listing: `fetch(start)` reads one page at offset `start` and `accept` folds its
/// data into the caller's accumulators, until `end` reports the last page.
async fn paged<D, Fut>(
    end: PageEnd,
    limit: Option<std::num::NonZeroU64>,
    mut fetch: impl FnMut(u64) -> Fut,
    mut accept: impl FnMut(D) -> Result<(), IndexingSourceError>,
) -> Result<(), IndexingSourceError>
where
    Fut: Future<Output = Result<Page<D>, IndexingSourceError>>,
{
    let mut start = 0_u64;
    loop {
        let Page {
            len,
            total,
            data,
        } = fetch(start).await?;
        accept(data)?;
        let reached_total = total.map(|total| start.saturating_add(len) >= total);
        let done = len == 0
            || match (limit, end) {
                // An unpaged (local) listing is complete unless `Total-Results` reports more.
                (None, _) => reached_total.unwrap_or(true),
                (Some(_), PageEnd::TotalOrShort) => reached_total.unwrap_or(len < u64::from(PAGE_LIMIT)),
                (Some(_), PageEnd::TotalOrEmpty) => reached_total.unwrap_or(false),
            };
        if done {
            return Ok(());
        }
        start = start
            .checked_add(len)
            .ok_or_else(|| IndexingSourceError::Decode("pagination offset overflow".to_owned()))?;
    }
}

/// Splits a listing into its top-level items and the child attachments of each parent; notes
/// and other children are dropped.
fn split_listing(items: Vec<(types::Item, Option<ServerId>)>) -> (Vec<(types::Item, Option<ServerId>)>, ChildListing) {
    let mut members = Vec::new();
    let mut children: ChildListing = std::collections::HashMap::new();
    for (item, server_id) in items {
        match item.data.parent_item.clone() {
            None => members.push((item, server_id)),
            Some(parent) if item.data.item_type == "attachment" => {
                children.entry(parent).or_default().push((item, server_id))
            }
            Some(_) => {}
        }
    }
    (members, children)
}

/// Decodes prefetched attachment items back into generated items.
fn decode_prefetched(
    items: &[(serde_json::Value, Option<ServerId>)],
) -> Result<Vec<(types::Item, Option<ServerId>)>, IndexingSourceError> {
    items
        .iter()
        .map(|(value, server_id)| {
            serde_json::from_value(value.clone())
                .map(|item| (item, server_id.clone()))
                .map_err(|error| IndexingSourceError::Decode(error.to_string()))
        })
        .collect()
}

/// The parent key of a child attachment, `None` for any other item, after the envelope check.
fn attachment_parent_key(item: &types::Item) -> Result<Option<String>, IndexingSourceError> {
    check_envelope(item)?;
    if item.data.item_type != "attachment" {
        return Ok(None);
    }
    let Some(parent_key) = item.data.parent_item.clone() else {
        return Ok(None);
    };
    if !is_canonical_attachment_key(&parent_key) {
        return Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable {
                reason: format!("attachment {} has invalid current parentItem metadata", item.key),
            },
        });
    }
    Ok(Some(parent_key))
}

/// The read error a single-item read gives for a key the library does not hold.
fn item_not_found(key: &str) -> IndexingSourceError {
    IndexingSourceError::Read(ReadError(crate::zotero::transport::ZoteroApiError::Api {
        status: 404,
        message: format!("item {key} not found"),
    }))
}

/// Serializes an envelope-checked item's `data` with the envelope `key` and `version` merged in.
fn item_data_json(item: &types::Item) -> Result<serde_json::Value, IndexingSourceError> {
    let version = validate_item(item)?;
    let mut data = serde_json::to_value(&item.data).map_err(|error| IndexingSourceError::Decode(error.to_string()))?;
    if let Some(object) = data.as_object_mut() {
        object.insert("key".into(), item.key.clone().into());
        object.insert("version".into(), version.into());
    }
    Ok(data)
}

/// Validates the Zotero item envelope before any source projection.
fn confirmed_trashed(data: &types::ReadItemData) -> Result<bool, IndexingSourceError> {
    match data.deleted.as_ref() {
        None | Some(types::ReadTrashFlag::Boolean(false)) | Some(types::ReadTrashFlag::Integer(0)) => Ok(false),
        Some(types::ReadTrashFlag::Boolean(true)) | Some(types::ReadTrashFlag::Integer(1)) => Ok(true),
        Some(types::ReadTrashFlag::Integer(_)) => Err(IndexingSourceError::Decode("invalid binary trash flag".into())),
    }
}

/// The one envelope check per curated item: well-formed envelope, known item type, not trashed.
fn check_envelope(item: &types::Item) -> Result<(), IndexingSourceError> {
    validate_item(item)?;
    validate_item_type(item)?;
    if confirmed_trashed(&item.data)? {
        return Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::IncompatibleAttachment {
                reason: format!("item {} is trashed", item.key),
            },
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

/// Builds a brief disambiguator from one candidate using the shared generated
/// source projection, including the item's source date.
fn disambiguator(item: &types::Item) -> Result<TitleDisambiguator, IndexingSourceError> {
    validate_item(item)?;
    Ok(TitleDisambiguator {
        key: item.key.clone(),
        title: item.data.title.clone().unwrap_or_default(),
        item_type: item.data.item_type.clone(),
        creators: item
            .data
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
        date: item.data.date.clone().unwrap_or_default(),
    })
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
    let parsed = reqwest::Url::parse(location).map_err(|_| SourceOutcome::RetryablyUnavailable {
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
