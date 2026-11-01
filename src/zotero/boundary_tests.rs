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

use crate::zotero::contracts::{FulltextContent, Item, ItemBundle, PartialFailure, VersionedResponse, WriteConflict};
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
        data: types::ItemData {
            collections: Vec::new(),
            creators: Vec::new(),
            date_added: None,
            date_modified: None,
            item_type: "journalArticle".to_owned(),
            key: Some(key.to_owned()),
            parent_item: None,
            relations: None,
            tags: Vec::new(),
            title: Some(title.to_owned()),
            version: None,
            note: None,
            link_mode: None,
            content_type: None,
            filename: None,
            md5: None,
            mtime: None,
        },
        key: key.to_owned(),
        library: None,
        links: None,
        meta: None,
        version,
    }
}

fn sdk_tag(name: &str) -> types::Tag {
    types::Tag {
        tag: name.to_owned(),
        type_: None,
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

#[test]
fn item_contract_maps_from_sdk_and_exposes_values() {
    let sdk = sdk_item("ABCD1234", 42, "A Mapped Paper");
    let contract = Item::from(sdk);

    // Contract exposes the underlying values via Deref (for indexing etc.)
    assert_eq!(contract.key, "ABCD1234");
    assert_eq!(contract.version, 42);
    assert_eq!(contract.data.title.as_deref(), Some("A Mapped Paper"));
}

#[test]
fn collection_and_tag_contracts_map_from_sdk() {
    let coll = crate::zotero::contracts::Collection::from(types::Collection {
        data: types::CollectionData {
            key: Some("COLL01".to_owned()),
            name: "My Collection".to_owned(),
            parent_collection: None,
            relations: None,
            version: None,
        },
        key: "COLL01".to_owned(),
        library: None,
        links: None,
        meta: None,
        version: 7,
    });
    assert_eq!(coll.key, "COLL01");
    assert_eq!(coll.data.name, "My Collection");

    let tag = crate::zotero::contracts::Tag::from(sdk_tag("papers"));
    assert_eq!(tag.tag, "papers");
}

#[test]
fn fulltext_contract_maps_from_sdk() {
    let ft = FulltextContent::from(sdk_fulltext("hello"));
    assert_eq!(ft.content, "hello");
    assert_eq!(ft.total_pages, Some(3));
}

// =========================================================================
// (2) MCP fields survive the mapping (serialization + values)
// =========================================================================

#[test]
fn versioned_response_preserves_pages_and_version_context() {
    let resp = VersionedResponse {
        data: vec![Item::from(sdk_item("K1", 1, "One"))],
        library_version: Some(99),
        total_results: Some(100),
        server_id: None,
    };
    // pages/version context used by MCP pagination survives the boundary.
    assert_eq!(resp.library_version, Some(99));
    assert_eq!(resp.total_results, Some(100));
    assert_eq!(resp.data[0].key, "K1");
}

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

#[test]
fn write_conflict_contract_carries_structured_conflict_fields() {
    let conflict = WriteConflict {
        expected_version: 12,
        server_version: Some(15),
        message: "retry needed".to_owned(),
        retryable: true,
    };
    let outcome = crate::zotero::contracts::WriteOutcome::conflict(
        "patch_item",
        "KEY-1",
        &crate::zotero::contracts::WriteError::Conflict {
            item_key: "KEY-1".to_owned(),
            expected_version: 12,
            server_version: Some(15),
        },
    );
    assert_eq!(outcome.status, crate::zotero::contracts::WriteOutcomeStatus::Conflict);
    assert_eq!(outcome.target_key.as_deref(), Some("KEY-1"));
    let c = outcome.conflict.as_ref().unwrap();
    assert_eq!(c.expected_version, conflict.expected_version);
    assert_eq!(c.server_version, conflict.server_version);
    assert!(c.retryable);
    // Message and retryable fields are MCP-facing and must round-trip.
    let env = serde_json::to_value(c).unwrap();
    assert_eq!(env["expected_version"], 12);
    assert_eq!(env["server_version"], 15);
    assert_eq!(env["retryable"], true);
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
    let svc = driver
        .read_service()
        .map_err(|e| super::contracts::ReadError::from(crate::integrations::ZoteroApiError::Config(e.to_string())))?;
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

    let config = crate::integrations::ZoteroConfig {
        local_base_url: server.base_url(),
        web_base_url: server.base_url(),
        api_key: None,
        library_id: "0".into(),
        library_type: "users".into(),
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
    Ok(format!("{}:{}", parent.key, parent.payload.title.as_deref().unwrap_or("")))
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
    let config = crate::integrations::ZoteroConfig {
        local_base_url: server.base_url(),
        web_base_url: server.base_url(),
        api_key: None,
        library_id: "0".into(),
        library_type: "users".into(),
    };
    let service = crate::zotero::service::ZoteroService::new(
        crate::zotero::driver::LocalClient::from_shared_client_for_tests(client),
        &config,
        0,
    );

    let resolved = indexing_shaped_parent_resolution(&service, "KEYX2345").await.expect("curated resolution succeeds");
    assert_eq!(resolved, "KEYX2345:A Resolved Paper");
}
