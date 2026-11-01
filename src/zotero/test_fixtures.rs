//! Shared generated-SDK item fixtures for in-crate test modules.
//!
//! `types::ItemData` has no `Default` (its `itemType` field is required), so
//! every test module that mocks item responses needs a minimal constructor.
//! These helpers are the single shared copy of that fixture.

use crate::zotero::generated::zotero_web::types;

/// Constructs a minimal `ItemData` with the given item type and title.
///
/// All other fields are set to their empty/`None` defaults.
pub(crate) fn item_data(item_type: &str, title: &str) -> types::ItemData {
    types::ItemData {
        collections: Vec::new(),
        creators: Vec::new(),
        date_added: None,
        date_modified: None,
        item_type: item_type.into(),
        key: None,
        parent_item: None,
        relations: None,
        tags: Vec::new(),
        title: Some(title.into()),
        version: None,
        note: None,
        link_mode: None,
        content_type: None,
        filename: None,
        md5: None,
        mtime: None,
    }
}

/// Constructs a minimal `Item` with the given key, version, type, and title.
pub(crate) fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
    types::Item {
        data: item_data(item_type, title),
        key: key.into(),
        library: None,
        links: None,
        meta: None,
        version,
    }
}
