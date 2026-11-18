//! Shared generated-SDK item fixtures for in-crate test modules.
//!
//! Every test module that mocks item responses needs the same minimal item
//! fixture, so these helpers are the single shared copy of it. Fields not
//! relevant to a fixture come from the generated `Default` impl, while the
//! required wire fields (`itemType`, `key`, `version`) stay explicit.

use crate::zotero::generated::zotero_web::types;

/// Constructs read-side item data with the given item type and title.
///
/// All other fields are left at their `Default` values.
pub(crate) fn item_data(item_type: &str, title: &str) -> types::ReadItemData {
    types::ReadItemData {
        item_type: item_type.into(),
        title: Some(title.into()),
        ..Default::default()
    }
}

/// Constructs a minimal `Item` with the given key, version, type, and title.
pub(crate) fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
    types::Item {
        data: item_data(item_type, title),
        key: key.into(),
        version,
        ..Default::default()
    }
}
