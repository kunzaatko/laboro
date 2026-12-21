//! A Zotero library limited to some collections (`laboro mcp --scope`).
//!
//! A scope is the collections it names and all their subcollections, the expanded set
//! ([`ScopeSet`]). It is read from the collection listing and kept for [`FRESH_FOR`], so a
//! subcollection added later joins without a restart; a trashed collection is not in scope. An
//! item is in scope when one of its collections is; a child item (attachment, note, annotation)
//! when its parent is. Zotero has no query over several collections or a subtree, so searches and
//! tag listings read every collection of the set and merge here.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use serde_json::Value;

use crate::zotero::contracts::{Item, ReadError, SearchParams, Tag, TagListParams, VersionedResponse};
use crate::zotero::driver::SelectedReadService;
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_service::{IndexingSourceError, collection_key, subtree};
use crate::zotero::service::{MAX_PAGE_SIZE, page_size};
use crate::zotero::transport::ZoteroApiError;

/// How long an expanded set is used before the collections are read again.
const FRESH_FOR: Duration = Duration::from_secs(30);

/// Collections read at once by a merged search or tag listing.
const COLLECTIONS_IN_FLIGHT: usize = 4;

/// The collections a server is limited to, with the last expanded set.
#[derive(Debug, Clone)]
pub(crate) struct Scope {
    /// The named collections' keys, in the order named.
    roots: Arc<[String]>,
    cached: Arc<Mutex<Option<Read>>>,
}

/// An expanded set and when it was read.
type Read = (Instant, Arc<ScopeSet>);

/// A listing read to its end, with the newest library version.
type Listing<T> = (Vec<T>, Option<i64>);

impl Scope {
    /// The scope of the collections `selectors` name, by key or exact unique name, in `listed`
    /// (the library's collections, without trashed ones). An unknown or ambiguous name fails.
    pub(crate) fn resolve(
        selectors: &[String],
        listed: &[crate::zotero::Collection],
    ) -> Result<Self, IndexingSourceError> {
        let listed: Vec<types::Collection> = listed.iter().map(|collection| collection.0.clone()).collect();
        let mut roots: Vec<String> = Vec::new();
        for selector in selectors {
            let key = collection_key(&listed, selector)?.to_owned();
            if !roots.contains(&key) {
                roots.push(key);
            }
        }
        let set = ScopeSet::new(&roots, &listed);
        Ok(Self {
            roots: roots.into(),
            cached: Arc::new(Mutex::new(Some((Instant::now(), Arc::new(set))))),
        })
    }

    /// The expanded set, read again from the collection listing once it is older than
    /// [`FRESH_FOR`].
    pub(crate) async fn set(&self, svc: &SelectedReadService<'_>) -> Result<Arc<ScopeSet>, ReadError> {
        let cached = self.cached.lock().ok().and_then(|cached| cached.clone());
        if let Some((read, set)) = cached
            && read.elapsed() < FRESH_FOR
        {
            return Ok(set);
        }
        let listed: Vec<types::Collection> =
            svc.list_all_collections(false).await?.into_iter().map(|collection| collection.0).collect();
        let set = Arc::new(ScopeSet::new(&self.roots, &listed));
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some((Instant::now(), Arc::clone(&set)));
        }
        Ok(set)
    }
}

/// The scoped collections with all their subcollections, at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScopeSet {
    /// The named collections that exist, in the order named; new objects are filed into the first.
    roots: Vec<String>,
    /// The named collections and their subcollections.
    keys: BTreeSet<String>,
}

impl ScopeSet {
    /// The set below `roots` in the collection tree `listed` describes.
    pub(crate) fn new(roots: &[String], listed: &[types::Collection]) -> Self {
        let roots: Vec<String> =
            roots.iter().filter(|root| listed.iter().any(|collection| collection.key == **root)).cloned().collect();
        let keys = subtree(listed, &roots).into_iter().collect();
        Self {
            roots,
            keys,
        }
    }

    /// Every collection key in scope, sorted.
    pub(crate) fn collections(&self) -> impl Iterator<Item = &String> {
        self.keys.iter()
    }

    pub(crate) fn has_collection(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    /// Whether `key` is one of the named collections, which stay where they are.
    pub(crate) fn is_root(&self, key: &str) -> bool {
        self.roots.iter().any(|root| root == key)
    }

    /// The collection new items and collections are filed into.
    pub(crate) fn first(&self) -> Option<&str> {
        self.roots.first().map(String::as_str)
    }

    /// Whether one of `collections` is in scope.
    pub(crate) fn holds(&self, collections: &[String]) -> bool {
        collections.iter().any(|key| self.has_collection(key))
    }

    /// Whether item `data` (JSON) is in scope by its own collections.
    pub(crate) fn holds_data(&self, data: &Value) -> bool {
        data.get("collections")
            .and_then(Value::as_array)
            .is_some_and(|keys| keys.iter().filter_map(Value::as_str).any(|key| self.has_collection(key)))
    }

    /// Whether `item` is in scope: by its collections, or a child item by its parent's.
    pub(crate) async fn holds_item(&self, svc: &SelectedReadService<'_>, item: &Item) -> Result<bool, ReadError> {
        let Some(parent) = item.data.parent_item.as_deref().filter(|parent| !parent.is_empty()) else {
            return Ok(self.holds(&item.data.collections));
        };
        match svc.get_item(parent).await {
            Ok(parent) => Ok(self.holds(&parent.data.data.collections)),
            Err(error) if is_not_found(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The item `key`, or not found when it is outside the scope.
    pub(crate) async fn item(
        &self,
        svc: &SelectedReadService<'_>,
        key: &str,
    ) -> Result<VersionedResponse<Item>, ReadError> {
        let item = svc.get_item(key).await?;
        if self.holds_item(svc, &item.data).await? {
            Ok(item)
        } else {
            Err(not_found())
        }
    }

    /// The keys of `keys` whose items are in scope, read in batches.
    pub(crate) async fn held(
        &self,
        svc: &SelectedReadService<'_>,
        keys: &[String],
    ) -> Result<HashSet<String>, ReadError> {
        let mut held = HashSet::new();
        for (key, item) in svc.items_by_key(keys).await? {
            if self.holds_item(svc, &item).await? {
                held.insert(key);
            }
        }
        Ok(held)
    }

    /// `params`' search over every collection in scope: each collection's matches, each item once,
    /// sorted as asked and paged here. One collection is searched and paged by Zotero.
    pub(crate) async fn search(
        &self,
        svc: &SelectedReadService<'_>,
        params: &SearchParams<'_>,
    ) -> Result<VersionedResponse<Vec<Item>>, ReadError> {
        if let [only] = self.keys.iter().collect::<Vec<_>>().as_slice() {
            return svc
                .search_items_advanced(&SearchParams {
                    collection_key: Some(only),
                    ..*params
                })
                .await;
        }
        let pages = futures::stream::iter(self.keys.iter().cloned())
            .map(|key| async move {
                let key = key.as_str();
                all_pages(move |offset| async move {
                    svc.search_items_advanced(&SearchParams {
                        collection_key: Some(key),
                        limit: Some(MAX_PAGE_SIZE),
                        offset,
                        ..*params
                    })
                    .await
                })
                .await
            })
            .buffered(COLLECTIONS_IN_FLIGHT)
            .collect::<Vec<_>>()
            .await;
        let (items, version) = merged(pages, |item| item.key.clone())?;
        let mut items = sorted(items, params.sort_field, params.sort_direction);
        Ok(page(&mut items, params.offset, params.limit, version))
    }

    /// The tags of the items in scope (each collection's, merged), with `params`' prefix (any case)
    /// and paging. One collection without a prefix is paged by Zotero.
    pub(crate) async fn tags(
        &self,
        svc: &SelectedReadService<'_>,
        params: &TagListParams<'_>,
    ) -> Result<VersionedResponse<Vec<Tag>>, ReadError> {
        if let ([only], None) = (self.keys.iter().collect::<Vec<_>>().as_slice(), params.prefix) {
            return svc.collection_item_tags(only, params.limit, params.offset).await;
        }
        let pages = futures::stream::iter(self.keys.iter().cloned())
            .map(|key| async move {
                let key = key.as_str();
                all_pages(move |offset| svc.collection_item_tags(key, Some(MAX_PAGE_SIZE), offset)).await
            })
            .buffered(COLLECTIONS_IN_FLIGHT)
            .collect::<Vec<_>>()
            .await;
        let (tags, version) = merged(pages, |tag| (tag.tag.clone(), tag.type_))?;
        let prefix = params.prefix.map(str::to_lowercase).unwrap_or_default();
        let mut tags: Vec<Tag> = tags.into_iter().filter(|tag| tag.tag.to_lowercase().starts_with(&prefix)).collect();
        tags.sort_by_cached_key(|tag| (tag.tag.to_lowercase(), tag.tag.clone()));
        Ok(page(&mut tags, params.offset, params.limit, version))
    }
}

/// What Zotero answers for a key the library does not hold.
pub(crate) fn not_found() -> ReadError {
    ReadError(ZoteroApiError::Api {
        status: 404,
        message: "Zotero API returned 404 Not Found".to_owned(),
    })
}

pub(crate) fn is_not_found(error: &ReadError) -> bool {
    matches!(
        error.0,
        ZoteroApiError::Api {
            status: 404,
            ..
        }
    )
}

/// Every page of a listing, `MAX_PAGE_SIZE` at a time, with the newest library version.
async fn all_pages<T, F, Fut>(read: F) -> Result<Listing<T>, ReadError>
where
    F: Fn(u64) -> Fut,
    Fut: Future<Output = Result<VersionedResponse<Vec<T>>, ReadError>>,
{
    let (mut all, mut version) = (Vec::new(), None);
    loop {
        let page = read(all.len() as u64).await?;
        version = version.max(page.library_version);
        let returned = page.data.len();
        all.extend(page.data);
        let total_reached = page.total_results.is_some_and(|total| all.len() as u64 >= total);
        if returned < MAX_PAGE_SIZE || total_reached {
            return Ok((all, version));
        }
    }
}

/// The listings' entries, each once by `identity`, in listing order, with the newest version.
fn merged<T, K: Eq + std::hash::Hash>(
    listings: Vec<Result<Listing<T>, ReadError>>,
    identity: impl Fn(&T) -> K,
) -> Result<Listing<T>, ReadError> {
    let (mut all, mut seen, mut newest) = (Vec::new(), HashSet::new(), None);
    for listing in listings {
        let (entries, version) = listing?;
        newest = newest.max(version);
        all.extend(entries.into_iter().filter(|entry| seen.insert(identity(entry))));
    }
    Ok((all, newest))
}

/// `offset..offset + limit` of `all` (Zotero's page size rules), with the whole count as the total.
fn page<T>(all: &mut Vec<T>, offset: u64, limit: Option<usize>, version: Option<i64>) -> VersionedResponse<Vec<T>> {
    let total = all.len() as u64;
    let start = usize::try_from(offset).unwrap_or(usize::MAX).min(all.len());
    let size = usize::try_from(page_size(limit).get()).unwrap_or(MAX_PAGE_SIZE);
    let data: Vec<T> = all.drain(start..).take(size).collect();
    VersionedResponse {
        data,
        library_version: version,
        total_results: Some(total),
        server_id: None,
    }
}

/// `items` sorted by Zotero's `sort` field (default `dateModified`) and `direction` (default
/// descending for `dateAdded` and `dateModified`, else ascending), compared without case; items
/// without a value come last, ties go by key.
fn sorted(items: Vec<Item>, sort: Option<&str>, direction: Option<&str>) -> Vec<Item> {
    let field = sort.unwrap_or("dateModified");
    let descending = direction.map_or(matches!(field, "dateAdded" | "dateModified"), |direction| direction == "desc");
    let mut keyed: Vec<(String, Item)> = items.into_iter().map(|item| (sort_value(&item, field), item)).collect();
    keyed.sort_by(|(left, left_item), (right, right_item)| {
        let order = if descending {
            right.cmp(left)
        } else {
            left.cmp(right)
        };
        left.is_empty().cmp(&right.is_empty()).then(order).then_with(|| left_item.key.cmp(&right_item.key))
    });
    keyed.into_iter().map(|(_, item)| item).collect()
}

/// An item's value of a sort field, lower-cased: the first creator's last name for `creator`,
/// the parsed date for `date`, else the field itself.
fn sort_value(item: &Item, field: &str) -> String {
    let value = match field {
        "creator" => {
            item.data.creators.first().and_then(|creator| creator.last_name.clone().or_else(|| creator.name.clone()))
        }
        "date" => item.meta.as_ref().and_then(|meta| meta.parsed_date.clone()).or_else(|| item.data.date.clone()),
        _ => serde_json::to_value(&item.data)
            .ok()
            .and_then(|data| data.get(field).and_then(Value::as_str).map(str::to_owned)),
    };
    value.unwrap_or_default().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(key: &str, name: &str, parent: Option<&str>) -> types::Collection {
        serde_json::from_value(serde_json::json!({
            "key": key, "version": 1,
            "data": {"key": key, "name": name, "parentCollection": parent.map_or(Value::Bool(false), Value::from)}
        }))
        .expect("collection")
    }

    /// Thesis (THESIS01) > Chapter 2 (CHAPTER2) > Figures (FIGURES1); Other (OTHER001); two named
    /// Drafts.
    fn library() -> Vec<crate::zotero::Collection> {
        [
            collection("THESIS01", "Thesis", None),
            collection("CHAPTER2", "Chapter 2", Some("THESIS01")),
            collection("FIGURES1", "Figures", Some("CHAPTER2")),
            collection("OTHER001", "Other", None),
            collection("DRAFTS01", "Drafts", None),
            collection("DRAFTS02", "Drafts", Some("OTHER001")),
        ]
        .into_iter()
        .map(Into::into)
        .collect()
    }

    fn set(scope: &Scope) -> ScopeSet {
        scope.cached.lock().expect("lock").as_ref().map(|(_, set)| (**set).clone()).expect("a set")
    }

    #[test]
    fn a_scope_holds_the_named_collections_and_their_subcollections() {
        let scope = Scope::resolve(&["Chapter 2".into(), "OTHER001".into()], &library()).expect("resolves");
        let set = set(&scope);
        assert_eq!(set.collections().collect::<Vec<_>>(), ["CHAPTER2", "DRAFTS02", "FIGURES1", "OTHER001"]);
        assert_eq!(set.first(), Some("CHAPTER2"));
        assert!(set.is_root("OTHER001") && !set.is_root("FIGURES1"));
        assert!(set.holds(&["THESIS01".into(), "FIGURES1".into()]));
        assert!(!set.holds(&["THESIS01".into()]));
        assert!(set.holds_data(&serde_json::json!({"collections": ["DRAFTS02"]})));
        assert!(!set.holds_data(&serde_json::json!({"collections": []})));
    }

    #[test]
    fn unknown_and_ambiguous_names_fail_and_name_the_selector() {
        let unknown = Scope::resolve(&["Nope".into()], &library()).expect_err("unknown");
        assert!(unknown.to_string().contains("\"Nope\""), "{unknown}");
        let ambiguous = Scope::resolve(&["Drafts".into()], &library()).expect_err("ambiguous");
        assert!(matches!(ambiguous, IndexingSourceError::AmbiguousCollection { .. }), "{ambiguous}");
    }

    #[test]
    fn a_collection_no_longer_listed_leaves_the_scope_with_its_subtree() {
        let listed: Vec<types::Collection> = library().into_iter().map(|collection| collection.0).collect();
        let without: Vec<types::Collection> =
            listed.iter().filter(|collection| collection.key != "CHAPTER2").cloned().collect();
        let set = ScopeSet::new(&["THESIS01".into(), "CHAPTER2".into()], &without);
        assert_eq!(set.collections().collect::<Vec<_>>(), ["THESIS01"]);
        assert_eq!(set.first(), Some("THESIS01"));
    }

    fn item(key: &str, title: &str, modified: &str, creator: Option<&str>) -> Item {
        let creators: Vec<Value> =
            creator.into_iter().map(|name| serde_json::json!({"creatorType": "author", "lastName": name})).collect();
        serde_json::from_value::<types::Item>(serde_json::json!({
            "key": key, "version": 1,
            "data": {"key": key, "itemType": "book", "title": title, "dateModified": modified, "creators": creators,
                     "tags": [], "collections": []}
        }))
        .expect("item")
        .into()
    }

    #[test]
    fn merged_items_sort_by_the_field_with_missing_values_last() {
        let items = || {
            vec![
                item("AAAAAAAA", "beta", "2024-01-01T00:00:00Z", Some("Zed")),
                item("BBBBBBBB", "Alpha", "2025-01-01T00:00:00Z", None),
                item("CCCCCCCC", "", "2023-01-01T00:00:00Z", Some("adams")),
            ]
        };
        let keys = |items: Vec<Item>| items.into_iter().map(|item| item.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(sorted(items(), Some("title"), None)), ["BBBBBBBB", "AAAAAAAA", "CCCCCCCC"]);
        assert_eq!(keys(sorted(items(), Some("title"), Some("desc"))), ["AAAAAAAA", "BBBBBBBB", "CCCCCCCC"]);
        assert_eq!(keys(sorted(items(), Some("creator"), Some("asc"))), ["CCCCCCCC", "AAAAAAAA", "BBBBBBBB"]);
        assert_eq!(keys(sorted(items(), None, None)), ["BBBBBBBB", "AAAAAAAA", "CCCCCCCC"], "newest first");
    }

    #[test]
    fn merging_keeps_the_first_of_each_and_pages_with_the_whole_count() {
        let listings = vec![Ok((vec![1, 2, 3], Some(5))), Ok((vec![3, 4], Some(7)))];
        let (mut all, version) = merged(listings, |n| *n).expect("merged");
        assert_eq!((all.as_slice(), version), (&[1, 2, 3, 4][..], Some(7)));
        let second = page(&mut all, 1, Some(2), version);
        assert_eq!((second.data, second.total_results), (vec![2, 3], Some(4)));
        let past = page(&mut vec![1, 2], 5, None, None);
        assert!(past.data.is_empty());
    }
}
