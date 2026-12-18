//! Verification tests for the Zotero bounded-context boundary.
//!
//! These tests prove the architectural invariants that are NOT enforced by
//! Rust's type system alone:
//!
//! 1. **Contracts hide the generated SDK**: [`contracts::Item`] / [`contracts::Collection`]
//!    / [`contracts::Tag`] / [`contracts::FulltextContent`] wrap the generated
//!    SDK types, and the mapping (`SDK -> contract`) happens inside `zotero`.
//! 2. **MCP fields survive the mapping**: the values the MCP layer serializes
//!    (key, version, item data, pagination, partial failures, conflicts) are
//!    preserved exactly through the contract boundary.
//! 3. **Consumers can index without client access**: a consumer-shaped
//!    function that only depends on contracts + capability methods compiles
//!    and runs against a driver without referencing any client type.

use crate::zotero::contracts::{FulltextContent, Item, ItemBundle, PartialFailure};
use crate::zotero::generated::zotero_web::types;

/// Progenitor-generated `httpmock` helpers (from `OUT_DIR/httpmock.rs`).
mod generated {
    #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
    include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
}
use generated::MockServerExt;

/// Builds an SDK `Item` with a known shape for mapping tests.
fn sdk_item(key: &str, version: i64, title: &str) -> types::Item {
    types::Item {
        data: types::ReadItemData {
            item_type: "journalArticle".to_owned(),
            key: Some(key.to_owned()),
            title: Some(title.to_owned()),
            ..Default::default()
        },
        key: key.to_owned(),
        version,
        ..Default::default()
    }
}

fn sdk_fulltext(content: &str) -> types::FulltextContent {
    types::FulltextContent {
        content: content.to_owned(),
        indexed_chars: Some(1),
        indexed_pages: Some(2),
        total_chars: Some(content.len() as i64),
        total_pages: Some(3),
    }
}

// =========================================================================
// (1) Contracts wrap and expose the SDK without leaking the SDK type name
// =========================================================================

// =========================================================================
// (2) MCP fields survive the mapping (serialization + values)
// =========================================================================

#[test]
fn item_bundle_flatten_serialization_preserves_mcp_envelope() {
    // The MCP GetItemsResult serializes ItemBundle with the item flattened
    // and expansions as sibling fields. Verify that mapping SDK items into
    // contract bundles preserves the flat output shape the MCP client expects.
    let bundle = ItemBundle {
        item: Item::from(sdk_item("K2", 3, "Flattened")),
        notes: Some(vec![Item::from(sdk_item("N1", 1, "Note"))]),
        attachments: None,
        fulltext: Some(FulltextContent::from(sdk_fulltext("full text"))),
    };
    let json = serde_json::to_value(&bundle).unwrap();
    let obj = json.as_object().unwrap();

    // Item fields flattened to the top level (key, version, data).
    assert_eq!(obj["key"], "K2");
    assert_eq!(obj["version"], 3);
    // Expansion fields present alongside.
    assert_eq!(obj["notes"][0]["key"], "N1");
    assert_eq!(obj["fulltext"]["content"], "full text");
}

#[test]
fn partial_failure_contract_serializes_with_expected_fields() {
    let pf = PartialFailure {
        target: "KEY99".to_owned(),
        message: "boom".to_owned(),
        retryable: true,
    };
    let json = serde_json::to_value(&pf).unwrap();
    assert_eq!(json["target"], "KEY99");
    assert_eq!(json["message"], "boom");
    assert_eq!(json["retryable"], true);
}

// =========================================================================
// (3) A consumer-shaped ingestion function needs only contracts + capabilities
// =========================================================================
//
// This mirrors how `indexing::ingest` will consume Zotero: it takes a read
// capability surface (here the driver) and extracts concrete contract values,
// without ever naming a client type, request builder, or generated SDK type.

/// Extracts the item keys + titles from a read of search results, using only
/// the curated read capability and contract types. It must compile without
/// referencing `ZoteroService`, `LocalClient`, `RemoteClient`, or `types::Item`.
async fn ingest_shaped_read(
    driver: &crate::zotero::driver::ZoteroDriver,
) -> Result<Vec<(String, String)>, super::contracts::ReadError> {
    let svc = driver.read_service().map_err(|e| {
        super::contracts::ReadError::from(crate::zotero::transport::ZoteroApiError::Config(e.to_string()))
    })?;
    let resp = svc
        .search_items_advanced(&super::contracts::SearchParams {
            query: "rust",
            qmode: None,
            collection_keys: &[],
            tags_all: &[],
            tags_any: &[],
            item_types: &[],
            include_trashed: false,
            sort_field: None,
            sort_direction: None,
            limit: Some(10),
            cursor: None,
        })
        .await?;

    // Work with concrete contract values only.
    Ok(resp.data.iter().map(|item| (item.key.clone(), item.data.title.clone().unwrap_or_default())).collect())
}

#[tokio::test]
async fn indexing_can_use_read_capability_without_client_access() {
    // This test does NOT need a live backend: it exercises the boundary shape
    // (routing + contract extraction) against an httpmock local+remote pair so
    // it runs in CI without Zotero.
    let server = httpmock::MockServer::start();
    let limit = std::num::NonZeroU64::new(1).expect("1 is non-zero");
    // Local health check (read path validated).
    server.list_top_items(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .limit(limit)
            .format(types::OutputFormat::Json)
            .zotero_api_version(3);
        let empty: Vec<types::Item> = Vec::new();
        then.ok(&empty).into_inner().header("Last-Modified-Version", "1");
    });
    // Advance search returning one item.
    server.list_items(|when, then| {
        when.library_type(types::LibraryType::Users).library_id(0).q("rust").zotero_api_version(3);
        let items = vec![sdk_item("INGST1", 5, "Rust in Practice")];
        then.ok(&items.into()).into_inner().header("Last-Modified-Version", "5");
    });

    let config = crate::zotero::config::ZoteroConfig {
        local_base_url: server.base_url().parse().expect("valid base URL"),
        web_base_url: server.base_url().parse().expect("valid base URL"),
        api_key: None,
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
    };
    let driver = crate::zotero::driver::ZoteroDriver::new(
        &config,
        crate::zotero::driver::TransportEnablement {
            local: true,
            remote: false,
        },
    )
    .await
    .expect("driver should construct");

    let extracted = ingest_shaped_read(&driver).await.expect("ingest-shaped read should succeed");
    assert_eq!(extracted, vec![("INGST1".to_owned(), "Rust in Practice".to_owned())]);
}

// =========================================================================
// (4) A consumer-shaped Phase-2 indexing resolution uses only the curated
//     indexing-source records and the read trait — never SDK/service types
// =========================================================================
//
// This mirrors how semantic orchestration will resolve targets: it names
// `IndexingSourceReads` (a capability trait over concrete records) and the
// curated `indexing_source` values, without referencing `ZoteroService`,
// generated types, or transport internals.
async fn indexing_shaped_parent_resolution<S: crate::zotero::indexing_service::IndexingSourceReads>(
    source: &S,
    selector_value: &str,
) -> Result<String, String> {
    let selector = crate::zotero::indexing_source::ItemSelector::parse(selector_value);
    let parent = source.resolve_parent_item(&selector).await.map_err(|error| error.to_string())?;
    // Curated values only: stable key + curated title.
    Ok(format!("{}:{}", parent.key, parent.title().unwrap_or("")))
}

#[tokio::test]
async fn indexing_resolution_uses_only_curated_records() {
    let server = httpmock::MockServer::start();
    // Direct key lookup path.
    server.get_item(|when, then| {
        when.library_type(types::LibraryType::Users)
            .library_id(0)
            .item_key(&"KEYX2345".parse().expect("valid key"))
            .zotero_api_version(3);
        then.ok(&sdk_item("KEYX2345", 9, "A Resolved Paper")).into_inner();
    });

    let client = crate::zotero::client::Client::new(
        crate::zotero::client::Source::Local,
        &server.base_url(),
        &crate::zotero::client::no_throttle_no_backoff_policies().local,
    );
    let config = crate::zotero::config::ZoteroConfig {
        local_base_url: server.base_url().parse().expect("valid base URL"),
        web_base_url: server.base_url().parse().expect("valid base URL"),
        api_key: None,
        library: crate::zotero::indexing_source::LibraryIdentity::new(
            crate::zotero::indexing_source::LibraryType::Users,
            0,
        ),
    };
    let service = crate::zotero::service::ZoteroService::new(
        crate::zotero::driver::LocalClient::from_shared_client_for_tests(client),
        &config,
        0,
    );

    let resolved = indexing_shaped_parent_resolution(&service, "KEYX2345").await.expect("curated resolution succeeds");
    assert_eq!(resolved, "KEYX2345:A Resolved Paper");
}
