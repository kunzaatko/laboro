//! SDK-backed indexing-source reads (`zotero-indexing-source-contract`): the adapter between the
//! generated SDK and the curated records of [`crate::zotero::indexing_source`]. It owns
//!
//! - key, citation key and exact normalized title parent resolution (ambiguity reported with
//!   disambiguators),
//! - batched target reads: the whole library and collections from listings that carry each
//!   parent's child attachments, item keys in `itemKey` batches, and unpaged local listings,
//! - collection-tree traversal from one collection listing,
//! - parent/attachment relationship verification against `parentItem`/`contentType` metadata
//!   (never filename suffixes),
//! - local-first attachment-byte resolution with a `file://` redirect probe and web download
//!   streams.
//!
//! Resolved parents and attachments carry the item `data` as JSON (with the envelope `key` and
//! `version` merged in) so the semantic capability can project payloads from a constant field
//! allowlist; generated SDK types never cross the Zotero boundary.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::convert::TryInto;
use std::future::Future;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::OnceLock;

use futures::StreamExt;
use thiserror::Error;

use crate::zotero::client::{RequestClass, Source};
use crate::zotero::contracts::{ReadError, map_progenitor_error};
use crate::zotero::driver::{ReadCapable, TransportClient};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{
    AttachmentSource, ItemSelector, LibraryIdentity, PrefetchedAttachments, ResolvedAttachmentMetadata,
    ResolvedAttachmentTarget, ResolvedParentItem, SourceOutcome, TitleDisambiguator, TitleSelector, is_item_key,
    is_pdf,
};
use crate::zotero::service::ZoteroService;
use crate::zotero::transport::ZoteroApiError;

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

/// The key of the collection `name` names: a collection key, else the exact name of exactly one
/// collection. A key wins, so the `collections` keys of `item list --json` can be passed back.
pub(crate) fn collection_key<'a>(
    collections: &'a [types::Collection],
    name: &str,
) -> Result<&'a str, IndexingSourceError> {
    if let Some(collection) = collections.iter().find(|item| item.key == name) {
        return Ok(&collection.key);
    }
    let mut matches: Vec<&str> =
        collections.iter().filter(|item| item.data.name == name).map(|item| item.key.as_str()).collect();
    matches.sort_unstable();
    match matches.as_slice() {
        [] => Err(IndexingSourceError::CollectionNotFound(name.to_owned())),
        [key] => Ok(key),
        _ => Err(IndexingSourceError::AmbiguousCollection {
            name: name.to_owned(),
            candidates: matches.into_iter().map(str::to_owned).collect(),
        }),
    }
}

/// The listed collections of the subtrees below `roots`, breadth-first, each once (overlapping
/// roots and malformed parent cycles are visited once).
pub(crate) fn subtree(collections: &[types::Collection], roots: &[String]) -> Vec<String> {
    let mut subcollections: HashMap<&str, Vec<&str>> = HashMap::new();
    for collection in collections {
        if let Some(types::CollectionDataParentCollection::String(parent)) = &collection.data.parent_collection {
            subcollections.entry(parent.as_str()).or_default().push(collection.key.as_str());
        }
    }
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = roots.iter().filter(|key| visited.insert((*key).clone())).cloned().collect();
    let mut order = Vec::new();
    while let Some(key) = queue.pop_front() {
        for child in subcollections.get(key.as_str()).into_iter().flatten() {
            if visited.insert((*child).to_owned()) {
                queue.push_back((*child).to_owned());
            }
        }
        order.push(key);
    }
    order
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

/// Page size for paginated web API reads (the web API's maximum).
const PAGE_LIMIT: NonZeroU64 = NonZeroU64::MIN.saturating_add(99);

/// Most item keys one `itemKey` read may name (the web API's maximum).
const ITEM_KEY_BATCH: usize = 50;

/// One item key and the parent it resolved to.
pub(crate) type ParentKeyResolution = (String, Result<ResolvedParentItem, IndexingSourceError>);

/// Child attachments of a listing by parent key.
type ChildListing = HashMap<String, Vec<types::Item>>;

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

/// The indexing-source reads of any read-capable Zotero service transport; `ZoteroDriver` composes
/// them local-first.
impl<TClient> ZoteroService<TClient>
where
    TClient: TransportClient + ReadCapable,
{
    /// Resolves one parent item by canonical key, citation key or exact normalized title.
    pub(crate) async fn resolve_parent_item(
        &self,
        selector: &ItemSelector,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        match selector {
            ItemSelector::Key(key) => self.curate_parent(self.get_item(key).await?.data).await,
            ItemSelector::CitationKeyOrTitle(value) => match self.resolve_parent_by_citation_key(value).await {
                Err(IndexingSourceError::ParentNotFound) => self.resolve_parent_by_title(value).await,
                resolved => resolved,
            },
        }
    }

    /// Resolves a collection key or exact name (a key wins) and traverses its descendants.
    #[cfg(test)]
    pub(crate) async fn resolve_collection_parents_by_name(
        &self,
        name: &str,
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        Ok(self.resolve_collection_listing(name).await?.0)
    }

    /// [`Self::resolve_collection_parents_by_name`], with every collection it listed.
    pub(crate) async fn resolve_collection_listing(
        &self,
        name: &str,
    ) -> Result<(Vec<ResolvedParentItem>, Vec<types::Collection>), IndexingSourceError> {
        let collections = self.list_all_collections(false).await?;
        let root = collection_key(&collections, name)?.to_owned();
        let parents = self.collection_parents_in(&collections, std::slice::from_ref(&root)).await?;
        Ok((parents, collections))
    }

    /// Enumerates all top-level parent items through ordinary pagination.
    pub(crate) async fn resolve_all_parent_items(&self) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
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
                    data: page,
                })
            },
            |page| {
                items.extend(page);
                Ok(())
            },
        )
        .await?;

        // `/items` lists every item, children included: top-level items are the parents and
        // child attachments are kept for their parent. Keep the explicit checks so malformed or
        // unusual responses cannot turn notes or children into indexing parents.
        let (members, mut children) = split_listing(items);
        let mut parents = Vec::with_capacity(members.len());
        for item in members {
            // Standalone attachments are targets themselves, but only PDFs.
            if item.data.item_type == "attachment" && !is_pdf(item.data.content_type.as_deref()) {
                continue;
            }
            let attachments = children.remove(&item.key).unwrap_or_default();
            parents.push(self.curate_listed_parent(item, attachments)?);
        }
        Ok(parents)
    }

    /// Keys of the items in Zotero's trash, including the children of trashed parents.
    pub(crate) async fn trashed_keys(&self) -> Result<BTreeSet<String>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let mut keys = BTreeSet::new();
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
                                .list_trashed_items()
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
                Ok(Page {
                    len: versioned.data.len() as u64,
                    total: versioned.total_results,
                    data: versioned.data,
                })
            },
            |page| {
                keys.extend(page.into_iter().map(|item| item.key));
                Ok(())
            },
        )
        .await?;
        Ok(keys)
    }

    /// Reads all direct attachment-child metadata without probing local files or requesting web
    /// bytes.
    pub(crate) async fn resolve_attachment_metadata(
        &self,
        library: LibraryIdentity,
        parent: &ResolvedParentItem,
    ) -> Result<Vec<AttachmentMetadataResolution>, IndexingSourceError> {
        let prefetched = parent
            .prefetched_from(self.gateway().source)
            .map(|prefetched| decode_prefetched(&prefetched.items))
            .transpose()?;
        if parent.is_standalone_attachment() {
            let item = match prefetched.and_then(|items| items.into_iter().find(|item| item.key == parent.key)) {
                Some(listed) => listed,
                None => self.get_item(&parent.key).await?.data,
            };
            return Ok(vec![AttachmentMetadataResolution {
                key: item.key.clone(),
                result: curate_attachment_metadata(library, parent, &item),
            }]);
        }
        let mut children = match prefetched {
            Some(children) => children,
            None => self.list_attachment_children(parent.key.as_str()).await?,
        };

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
            return Ok(vec![AttachmentMetadataResolution {
                key: child.key.clone(),
                result: curate_attachment_metadata(library, parent, &child),
            }]);
        }

        children.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(children
            .iter()
            .map(|child| AttachmentMetadataResolution {
                key: child.key.clone(),
                result: curate_attachment_metadata(library, parent, child),
            })
            .collect())
    }

    /// Resolves the byte source only after metadata planning has requested it.
    pub(crate) async fn resolve_attachment_bytes(
        &self,
        metadata: &ResolvedAttachmentMetadata,
    ) -> Result<ResolvedAttachmentTarget, IndexingSourceError> {
        let link_mode = metadata.link_mode();
        let source = match (self.gateway().source, link_mode) {
            (Source::Local, Some("imported_file" | "imported_url" | "linked_file")) => {
                let path = self.probe_local_attachment_path(metadata.key()).await.map_err(|outcome| {
                    IndexingSourceError::SourceUnavailable {
                        outcome,
                    }
                })?;
                AttachmentSource::LocalStored {
                    path,
                }
            }
            (Source::Remote, Some("imported_file" | "imported_url")) => AttachmentSource::WebBinary,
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

    /// Resolves parents by canonical item key with batched `itemKey` reads, in key order. A key the
    /// library does not hold resolves to the same 404 read error a single read gives.
    pub(crate) async fn resolve_parent_keys(
        &self,
        keys: &[String],
    ) -> Result<Vec<ParentKeyResolution>, IndexingSourceError> {
        let mut found = self.items_by_key(keys).await?;
        let mut parent_keys = Vec::new();
        for key in keys {
            if let Some(item) = found.get(key)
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
                    Some(item) => match attachment_parent_key(item) {
                        Err(error) => Err(error),
                        Ok(None) => curate_parent_with(item.clone(), None),
                        Ok(Some(parent_key)) => match found.get(&parent_key) {
                            None => Err(item_not_found(&parent_key)),
                            Some(parent) => curate_parent_with(item.clone(), Some(parent.clone())),
                        },
                    },
                };
                (key.clone(), result)
            })
            .collect())
    }

    /// Probes the local API's item-file redirect and returns the validated local path when the
    /// attachment is locally available. Isolated local unavailability classifies as
    /// retryable/missing, never deletion.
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

    /// Streams a web attachment download. Local resolution must have failed before this is called.
    pub(crate) async fn open_web_binary_stream(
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

    /// Reads all direct child attachments through the SDK's ordinary paging controls, failing when
    /// the Zotero server identity changes between pages.
    async fn list_attachment_children(&self, parent_key: &str) -> Result<Vec<types::Item>, IndexingSourceError> {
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
        Ok(children)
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

    /// Resolves the parent items reachable from `roots` through the collection tree that
    /// `collections` describes, each with the child attachments the collection listings
    /// returned. One item listing per reached collection; no per-item reads.
    async fn collection_parents_in(
        &self,
        collections: &[types::Collection],
        roots: &[String],
    ) -> Result<Vec<ResolvedParentItem>, IndexingSourceError> {
        // 1. Collect the members of every collection of the subtrees, deduplicated in stable
        //    order, and the child attachments the listings returned with them.
        let mut members: Vec<types::Item> = Vec::new();
        let mut seen_members: HashSet<String> = HashSet::new();
        let mut children: ChildListing = HashMap::new();
        for collection_key in subtree(collections, roots) {
            let (listed_members, listed_children) = split_listing(self.collection_items(&collection_key).await?);
            for item in listed_members {
                if seen_members.insert(item.key.clone()) {
                    members.push(item);
                }
            }
            for (parent, attachments) in listed_children {
                let known = children.entry(parent).or_default();
                for item in attachments {
                    if !known.iter().any(|listed| listed.key == item.key) {
                        known.push(item);
                    }
                }
            }
        }

        // 2. Child attachments whose parent no listing returned stand for that parent
        //    (attachment-first), read in one batch.
        let mut orphans: Vec<types::Item> = Vec::new();
        for (parent, attachments) in &mut children {
            if !seen_members.contains(parent) {
                orphans.append(attachments);
            }
        }
        orphans.sort_by(|left, right| left.key.cmp(&right.key));

        // 3. Curate every reached parent once, with its listed attachments.
        let mut resolved = Vec::with_capacity(members.len() + orphans.len());
        for item in members {
            let attachments = children.remove(&item.key).unwrap_or_default();
            resolved.push(self.curate_listed_parent(item, attachments)?);
        }
        if !orphans.is_empty() {
            let keys: Vec<String> = orphans.iter().map(|item| item.key.clone()).collect();
            for (_, result) in self.resolve_parent_keys(&keys).await? {
                resolved.push(result?);
            }
        }
        Ok(resolved)
    }

    /// Lists every item of one collection (its members and their child items), following
    /// ordinary pagination.
    async fn collection_items(&self, collection_key: &str) -> Result<Vec<types::Item>, IndexingSourceError> {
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
                        data: versioned.data,
                    })
                }
            },
            |page| {
                items.extend(page);
                Ok(())
            },
        )
        .await?;
        Ok(items)
    }

    /// Reads items by key with `itemKey`, at most [`ITEM_KEY_BATCH`] per request. Keys the
    /// library does not hold are absent from the result.
    pub(crate) async fn items_by_key(
        &self,
        keys: &[String],
    ) -> Result<HashMap<String, types::Item>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let wanted: HashSet<&str> = keys.iter().map(String::as_str).collect();
        let mut found = HashMap::new();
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
                    found.insert(item.key.clone(), item);
                }
            }
        }
        Ok(found)
    }

    /// Curates one generated item into a resolved parent record. An attachment item with a present
    /// `parentItem` redirects to that parent (attachment-first resolution); one without is a
    /// standalone attachment that serves as its own parent.
    async fn curate_parent(&self, item: types::Item) -> Result<ResolvedParentItem, IndexingSourceError> {
        let parent = match attachment_parent_key(&item)? {
            Some(parent_key) => Some(self.get_item(&parent_key).await?.data),
            None => None,
        };
        curate_parent_with(item, parent)
    }

    /// Curates a top-level item from a listing, carrying the child attachments the listing
    /// returned for it (a standalone attachment carries itself).
    fn curate_listed_parent(
        &self,
        item: types::Item,
        attachments: Vec<types::Item>,
    ) -> Result<ResolvedParentItem, IndexingSourceError> {
        let listed = if item.data.item_type == "attachment" {
            vec![item.clone()]
        } else {
            attachments
        };
        let mut parent = curate_parent_with(item, None)?;
        parent.prefetched = Some(PrefetchedAttachments {
            source: self.gateway().source,
            items: listed
                .iter()
                .map(|item| serde_json::to_value(item).map_err(|error| IndexingSourceError::Decode(error.to_string())))
                .collect::<Result<_, _>>()?,
        });
        Ok(parent)
    }

    /// The page limit for listings: none for the local API, which returns a whole listing in
    /// one response, and [`PAGE_LIMIT`] for the web API.
    fn listing_limit(&self) -> Option<NonZeroU64> {
        match self.gateway().source {
            Source::Local => None,
            Source::Remote => Some(PAGE_LIMIT),
        }
    }

    /// Every result of a quick search (`q`, in `mode`).
    async fn quick_search(
        &self,
        query: &str,
        mode: types::ItemSearchMode,
    ) -> Result<Vec<types::Item>, IndexingSourceError> {
        let lt = types::LibraryType::from(self.library_type);
        let limit = self.listing_limit();
        let mut items: Vec<types::Item> = Vec::new();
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
                    data: page,
                })
            },
            |page| {
                items.extend(page);
                Ok(())
            },
        )
        .await?;
        Ok(items)
    }

    /// Resolves a parent by exact normalized title: retrieves every result
    /// page of a `titleCreatorYear` search and compares normalized titles,
    /// failing as ambiguous (with disambiguators) or not-found rather than
    /// silently selecting an approximate candidate.
    async fn resolve_parent_by_title(&self, selector: &str) -> Result<ResolvedParentItem, IndexingSourceError> {
        let normalized = TitleSelector::normalize(selector);
        let items = self.quick_search(&normalized.normalized, types::ItemSearchMode::TitleCreatorYear).await?;
        let mut matches: Vec<types::Item> = items
            .into_iter()
            .filter(|item| item.data.title.as_deref().is_some_and(|title| normalized.matches(title)))
            .collect();
        match matches.len() {
            0 => Err(IndexingSourceError::ParentNotFound),
            1 => {
                let item = matches.remove(0);
                self.curate_parent(item).await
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
        let items = self.quick_search(citation_key, types::ItemSearchMode::Everything).await?;
        let mut matches: Vec<types::Item> = items
            .into_iter()
            .filter(|item| item.data.parent_item.is_none() && item.data.citation_key.as_deref() == Some(citation_key))
            .collect();
        match matches.len() {
            0 => Err(IndexingSourceError::ParentNotFound),
            1 => {
                let item = matches.remove(0);
                self.curate_parent(item).await
            }
            _ => Err(IndexingSourceError::AmbiguousCitationKey {
                citation_key: citation_key.to_owned(),
                candidates: Candidates(matches.iter().map(disambiguator).collect::<Result<Vec<_>, _>>()?),
            }),
        }
    }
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
    limit: Option<NonZeroU64>,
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
                (Some(_), PageEnd::TotalOrShort) => reached_total.unwrap_or(len < PAGE_LIMIT.get()),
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
fn split_listing(items: Vec<types::Item>) -> (Vec<types::Item>, ChildListing) {
    let mut members = Vec::new();
    let mut children: ChildListing = HashMap::new();
    for item in items {
        match item.data.parent_item.clone() {
            None => members.push(item),
            Some(parent) if item.data.item_type == "attachment" => children.entry(parent).or_default().push(item),
            Some(_) => {}
        }
    }
    (members, children)
}

/// Decodes prefetched attachment items back into generated items.
fn decode_prefetched(items: &[serde_json::Value]) -> Result<Vec<types::Item>, IndexingSourceError> {
    items
        .iter()
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|error| IndexingSourceError::Decode(error.to_string()))
        })
        .collect()
}

/// Curates one envelope-checked item (and, for a child attachment, its already read parent)
/// into a resolved parent record.
fn curate_parent_with(
    item: types::Item,
    parent: Option<types::Item>,
) -> Result<ResolvedParentItem, IndexingSourceError> {
    check_envelope(&item)?;
    if item.data.item_type == "attachment" {
        if let Some(parent) = parent {
            check_envelope(&parent)?;
            // Attachment-first: record which attachment pointed at the parent so attachment
            // resolution pins this child instead of an arbitrary compatible sibling.
            return Ok(ResolvedParentItem::new(
                parent.key.clone(),
                parent.version,
                item_data_json(&parent)?,
                Some(item.key),
            ));
        }
        // A top-level attachment is its own parent, pinned to itself.
        let key = item.key.clone();
        return Ok(ResolvedParentItem::new(key.clone(), item.version, item_data_json(&item)?, Some(key)));
    }
    Ok(ResolvedParentItem::new(item.key.clone(), item.version, item_data_json(&item)?, None))
}

/// Curates one compatible child attachment without touching its bytes.
fn curate_attachment_metadata(
    library: LibraryIdentity,
    parent: &ResolvedParentItem,
    item: &types::Item,
) -> Result<ResolvedAttachmentMetadata, IndexingSourceError> {
    let unavailable = |outcome| {
        Err(IndexingSourceError::SourceUnavailable {
            outcome,
        })
    };
    let incompatible = |reason| {
        unavailable(SourceOutcome::IncompatibleAttachment {
            reason,
        })
    };
    check_envelope(item)?;
    if item.data.item_type != "attachment" {
        return incompatible(format!("item {} is no longer an attachment", item.key));
    }
    if parent.is_standalone_attachment() {
        if item.key != parent.key || item.data.parent_item.is_some() {
            return incompatible(format!("attachment {} is no longer standalone", parent.key));
        }
    } else {
        match item.data.parent_item.as_deref() {
            Some(current) if !is_item_key(current) => {
                return unavailable(SourceOutcome::RetryablyUnavailable {
                    reason: format!("attachment {} has invalid current parentItem metadata", item.key),
                });
            }
            Some(current) if current != parent.key => {
                return incompatible(format!("attachment {} no longer belongs to parent {}", item.key, parent.key));
            }
            Some(_) => {}
            None => {
                return unavailable(SourceOutcome::RetryablyUnavailable {
                    reason: format!("attachment {} has no current parentItem metadata", item.key),
                });
            }
        }
    }
    if !is_pdf(item.data.content_type.as_deref()) {
        return incompatible(format!("attachment {} is not a PDF: contentType {:?}", item.key, item.data.content_type));
    }
    ResolvedAttachmentMetadata::new(library, item_data_json(item)?)
        .map_err(|error| IndexingSourceError::Decode(error.to_string()))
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
    if !is_item_key(&parent_key) {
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
    let mut data = serde_json::to_value(&item.data).map_err(|error| IndexingSourceError::Decode(error.to_string()))?;
    if let Some(object) = data.as_object_mut() {
        object.insert("key".into(), item.key.clone().into());
        object.insert("version".into(), item.version.into());
    }
    Ok(data)
}

/// The one envelope check per curated item: well-formed envelope, known item type, not trashed.
fn check_envelope(item: &types::Item) -> Result<(), IndexingSourceError> {
    validate_item(item)?;
    if !KNOWN_ITEM_TYPES.contains(&item.data.item_type.as_str()) {
        // Unknown types are retryable source uncertainty, not proof of a type change.
        return Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::RetryablyUnavailable {
                reason: format!("item {} has unknown itemType metadata", item.key),
            },
        });
    }
    let trashed = match item.data.deleted.as_ref() {
        None | Some(types::ReadTrashFlag::Boolean(false) | types::ReadTrashFlag::Integer(0)) => false,
        Some(types::ReadTrashFlag::Boolean(true) | types::ReadTrashFlag::Integer(1)) => true,
        Some(types::ReadTrashFlag::Integer(_)) => {
            return Err(IndexingSourceError::Decode("invalid binary trash flag".into()));
        }
    };
    if trashed {
        return Err(IndexingSourceError::SourceUnavailable {
            outcome: SourceOutcome::IncompatibleAttachment {
                reason: format!("item {} is trashed", item.key),
            },
        });
    }
    Ok(())
}

/// The envelope shape: a canonical key, a non-negative version, and `data.key`/`data.version`
/// agreeing with them when present.
fn validate_item(item: &types::Item) -> Result<(), IndexingSourceError> {
    if !is_item_key(&item.key) {
        return Err(IndexingSourceError::Decode(format!(
            "item envelope key must be eight uppercase ASCII letters or digits: {:?}",
            item.key
        )));
    }
    if item.version < 0 {
        return Err(IndexingSourceError::Decode(format!("item {} envelope version must be non-negative", item.key)));
    }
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
    Ok(())
}

/// The closed Zotero item-type vocabulary.
const KNOWN_ITEM_TYPES: &[&str] = &[
    "annotation",
    "attachment",
    "artwork",
    "audioRecording",
    "bill",
    "blogPost",
    "book",
    "bookSection",
    "case",
    "computerProgram",
    "conferencePaper",
    "dataset",
    "dictionaryEntry",
    "document",
    "email",
    "encyclopediaArticle",
    "film",
    "forumPost",
    "hearing",
    "instantMessage",
    "interview",
    "journalArticle",
    "letter",
    "magazineArticle",
    "manuscript",
    "map",
    "newspaperArticle",
    "note",
    "patent",
    "podcast",
    "preprint",
    "presentation",
    "radioBroadcast",
    "report",
    "software",
    "standard",
    "statute",
    "thesis",
    "tvBroadcast",
    "videoRecording",
    "webpage",
];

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
