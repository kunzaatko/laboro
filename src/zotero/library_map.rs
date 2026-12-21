//! The library map: the keys of the library's items and collections with their titles and names,
//! and the tags in use,
//! kept in the cache directory from every listing of the library, so shell completion offers keys
//! without a request. A listing of the whole library or of every collection replaces its part; a
//! partial listing adds to it. Only a cache: a failed write loses nothing but completions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::zotero::indexing_source::{LibraryIdentity, ResolvedParentItem};

/// The map of one library: `<cache_dir>/library/<type>-<id>.json`.
#[derive(Debug, Clone)]
pub(crate) struct LibraryMap {
    dir: PathBuf,
    name: String,
}

/// Item keys with their titles, collection keys with their paths (`Parent / Child`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Entries {
    #[serde(default)]
    pub(crate) items: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) collections: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) tags: BTreeSet<String>,
}

/// The items of a listing (key, title) and the tags on them.
#[derive(Debug, Default)]
pub(crate) struct Listed {
    items: Vec<(String, String)>,
    tags: BTreeSet<String>,
}

impl Listed {
    pub(crate) fn of(parents: &[ResolvedParentItem]) -> Self {
        Self {
            items: parents
                .iter()
                .map(|parent| (parent.key.clone(), parent.title().unwrap_or_default().to_owned()))
                .collect(),
            tags: parents
                .iter()
                .filter_map(|parent| parent.data.get("tags")?.as_array())
                .flatten()
                .filter_map(|tag| Some(tag.get("tag")?.as_str()?.to_owned()))
                .collect(),
        }
    }
}

impl LibraryMap {
    pub(crate) fn new(cache_dir: &Path, library: LibraryIdentity) -> Self {
        Self {
            dir: cache_dir.join("library"),
            name: format!("{}-{}.json", library.library_type.as_str(), library.library_id),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    /// The map, when a listing has written one.
    pub(crate) fn read(&self) -> Option<Entries> {
        serde_json::from_slice(&std::fs::read(self.path()).ok()?).ok()
    }

    /// Records listed items and their tags; `whole` replaces both (the whole library was
    /// listed). Blocking file I/O.
    pub(crate) fn record_items(&self, listed: Listed, whole: bool) {
        self.update(|entries| {
            if whole {
                entries.items.clear();
                entries.tags.clear();
            }
            entries.items.extend(listed.items);
            entries.tags.extend(listed.tags);
        });
    }

    /// Adds listed tag names. Blocking file I/O.
    pub(crate) fn record_tags(&self, tags: Vec<String>) {
        self.update(|entries| entries.tags.extend(tags));
    }

    /// Replaces the collections with `listed` (every collection, as the API returns them; trashed
    /// ones are left out). Blocking file I/O.
    pub(crate) fn record_collections(&self, listed: &[Value]) {
        let live: Vec<&Value> = listed
            .iter()
            .filter(|collection| collection.pointer("/data/deleted") != Some(&Value::Bool(true)))
            .collect();
        let field = |collection: &Value, name: &str| {
            collection.pointer(&format!("/data/{name}")).and_then(Value::as_str).map(str::to_owned)
        };
        let by_key: BTreeMap<String, (String, Option<String>)> = live
            .iter()
            .filter_map(|collection| {
                let key = collection.get("key")?.as_str()?.to_owned();
                Some((key, (field(collection, "name").unwrap_or_default(), field(collection, "parentCollection"))))
            })
            .collect();
        let path = |key: &str| {
            let mut names = Vec::new();
            let mut at = Some(key.to_owned());
            // Bounded by the number of collections, so a cycle cannot loop forever.
            for _ in 0..=by_key.len() {
                let Some((name, parent)) = at.as_deref().and_then(|key| by_key.get(key)) else {
                    break;
                };
                names.push(name.clone());
                at.clone_from(parent);
            }
            names.reverse();
            names.join(" / ")
        };
        let collections: BTreeMap<String, String> = by_key.keys().map(|key| (key.clone(), path(key))).collect();
        self.update(|entries| entries.collections = collections);
    }

    fn update(&self, change: impl FnOnce(&mut Entries)) {
        let mut entries = self.read().unwrap_or_default();
        change(&mut entries);
        if let Ok(bytes) = serde_json::to_vec(&entries)
            && let Err(error) = crate::atomic_file::write(&self.dir, &self.name, &bytes)
        {
            tracing::debug!("library map not written: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::indexing_source::LibraryType;

    fn parent(key: &str, title: &str, tags: &[&str]) -> ResolvedParentItem {
        let tags: Vec<Value> = tags.iter().map(|tag| json!({"tag": tag})).collect();
        ResolvedParentItem {
            key: key.into(),
            version: 1,
            data: json!({"key": key, "title": title, "tags": tags}),
            selected_attachment_key: None,
            prefetched: None,
        }
    }

    #[test]
    fn listings_add_items_and_tags_and_a_whole_listing_replaces_them() {
        let dir = tempfile::tempdir().expect("dir");
        let map = LibraryMap::new(dir.path(), LibraryIdentity::new(LibraryType::Users, 0));
        assert_eq!(map.read(), None, "nothing listed yet");
        map.record_items(Listed::of(&[parent("AAAA1111", "First", &["old"])]), false);
        map.record_items(Listed::of(&[parent("BBBB2222", "Second", &[])]), false);
        map.record_tags(vec!["listed".to_owned()]);
        let entries = map.read().expect("map");
        assert_eq!(entries.items.len(), 2);
        assert_eq!(entries.tags, BTreeSet::from(["listed".to_owned(), "old".to_owned()]));
        map.record_items(Listed::of(&[parent("CCCC3333", "Third", &["new"])]), true);
        let entries = map.read().expect("map");
        assert_eq!(entries.items, BTreeMap::from([("CCCC3333".to_owned(), "Third".to_owned())]));
        assert_eq!(entries.tags, BTreeSet::from(["new".to_owned()]));
    }

    #[test]
    fn collections_are_named_by_their_path_and_trashed_ones_left_out() {
        let dir = tempfile::tempdir().expect("dir");
        let map = LibraryMap::new(dir.path(), LibraryIdentity::new(LibraryType::Groups, 7));
        map.record_items(Listed::of(&[parent("AAAA1111", "First", &[])]), false);
        map.record_collections(&[
            json!({"key": "ROOT1111", "data": {"name": "Thesis", "parentCollection": false}}),
            json!({"key": "CHLD2222", "data": {"name": "Methods", "parentCollection": "ROOT1111"}}),
            json!({"key": "GONE3333", "data": {"name": "Old", "parentCollection": false, "deleted": true}}),
        ]);
        let entries = map.read().expect("map");
        assert_eq!(
            entries.collections,
            BTreeMap::from([
                ("CHLD2222".to_owned(), "Thesis / Methods".to_owned()),
                ("ROOT1111".to_owned(), "Thesis".to_owned()),
            ])
        );
        assert_eq!(entries.items.len(), 1, "collections leave the items alone");
    }
}
