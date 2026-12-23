//! Shared fixtures for in-crate test modules: generated-SDK items, the
//! Progenitor-generated `httpmock` helpers, test configurations and the
//! connection-probe mocks every driver needs.
//!
//! Fields not relevant to an item fixture come from the generated `Default`
//! impl, while the required wire fields (`itemType`, `key`, `version`) stay
//! explicit.

use std::num::NonZeroU64;

use crate::zotero::config::ZoteroConfig;
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};
use crate::zotero::transport::LAST_MODIFIED_VERSION_HEADER;

/// Progenitor-generated `httpmock` helpers (from `OUT_DIR/httpmock.rs`).
mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
pub(crate) use generated::MockServerExt;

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

/// A configuration for user library 0 with both APIs at `url`.
pub(crate) fn config_at(url: &str, api_key: Option<&str>) -> ZoteroConfig {
    config_at_urls(url, url, api_key)
}

/// A configuration for user library 0 with separate local and web URLs.
pub(crate) fn config_at_urls(local_url: &str, web_url: &str, api_key: Option<&str>) -> ZoteroConfig {
    ZoteroConfig {
        local_base_url: local_url.parse().expect("valid base URL"),
        web_base_url: web_url.parse().expect("valid base URL"),
        api_key: api_key.map(str::to_owned),
        library: LibraryIdentity::new(LibraryType::Users, 0),
    }
}

/// Mocks the library-version probe; `api_key` also requires the web API key.
pub(crate) fn mock_versions_ok(server: &httpmock::MockServer, api_key: Option<&str>) {
    server.list_top_items(|when, then| {
        let when = when
            .library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(NonZeroU64::new(1).expect("1 is non-zero"))
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        if let Some(api_key) = api_key {
            when.zotero_api_key(api_key);
        }
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1");
    });
}

/// Mocks the web API key check for `api_key`.
pub(crate) fn mock_current_key_ok(server: &httpmock::MockServer, api_key: &str) {
    server.get_current_key(|when, then| {
        when.zotero_api_key(api_key).zotero_api_version(3);
        then.ok(&types::KeyInfo {
            access: None,
            key: Some(api_key.to_owned()),
            user_id: 0,
            username: "test-user".to_owned(),
        });
    });
}
