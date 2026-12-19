//! Pure indexing functions: fingerprints, point IDs and point payloads.
//!
//! No I/O lives here; sync passes in everything (including the timestamp) so
//! outputs are deterministic and snapshot-testable.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::semantic::links::AttachmentLinks;
use crate::semantic::mineru::chunker::{Chunk, ChunkingConfig, Element};
use crate::semantic::profiles::Level;
use crate::zotero::indexing_source::LibraryIdentity;

/// Bumped whenever the payload layout changes in a way that needs a re-index.
pub(crate) const PAYLOAD_VERSION: &str = "6";

/// Fixed application namespace for UUIDv5 point IDs. Never change it.
const POINT_NAMESPACE: Uuid = Uuid::from_u128(0x6f1b_5c2e_8a4d_4f3b_9c71_2d5e_0a7b_4c19);

/// Everything that makes an attachment's points (chunk, element and page points) in one index stale
/// when it changes.
/// Parent-item metadata is deliberately absent. Field order is the canonical JSON order and must
/// not change.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FingerprintInputs<'a> {
    pub(crate) attachment_key: &'a str,
    pub(crate) md5: Option<&'a str>,
    pub(crate) mtime: Option<u64>,
    pub(crate) tier: &'a str,
    pub(crate) ocr_mode: &'a str,
    pub(crate) chunker_version: &'a str,
    /// The index's effective chunking.
    pub(crate) chunking: &'a ChunkingConfig,
    pub(crate) payload_version: &'a str,
    /// The enrichment settings, or null while enrichment is disabled.
    pub(crate) enrichment: Option<Value>,
    /// The definitions of the index's attachment-level vectors (chunk, element and page levels) with
    /// their endpoints ([`crate::semantic::profiles::Profiles::definition`]).
    pub(crate) vectors: Vec<Value>,
}

/// Everything that makes an item's document point in one index stale: the item's metadata (its
/// parent hash) and the index's document-level vectors.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DocumentFingerprintInputs<'a> {
    pub(crate) item_key: &'a str,
    pub(crate) parent_hash: &'a str,
    pub(crate) payload_version: &'a str,
    pub(crate) vectors: Vec<Value>,
}

fn sha256_json(value: &impl Serialize) -> String {
    // Serializing strings, numbers, options and JSON values cannot fail.
    hex::encode(Sha256::digest(serde_json::to_vec(value).unwrap_or_default()))
}

/// Lowercase-hex SHA-256 over the canonical JSON of the inputs.
pub(crate) fn fingerprint(inputs: &FingerprintInputs<'_>) -> String {
    sha256_json(inputs)
}

/// Lowercase-hex SHA-256 over the canonical JSON of the inputs.
pub(crate) fn document_fingerprint(inputs: &DocumentFingerprintInputs<'_>) -> String {
    sha256_json(inputs)
}

/// `value` with every object's keys in sorted order, so its serialization is canonical.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<&String, Value> = map.iter().map(|(key, item)| (key, sorted(item))).collect();
            Value::Object(ordered.into_iter().map(|(key, item)| (key.clone(), item)).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// Lowercase-hex SHA-256 over the canonical JSON (sorted keys) of the projected parent payload
/// together with the point's shared links (`links.item`, and `links.pdf` for chunk points). It
/// detects parent edits even where Zotero reports `version: 0` (local, unsynced libraries), and
/// points written before links existed or under another library identity.
pub(crate) fn parent_hash(parent_item: &Value, links: &Value) -> String {
    let hashed = json!({"parent_item": parent_item, "links": links});
    sha256_json(&sorted(&hashed))
}

/// Deterministic point ID for chunk `ordinal` of an attachment at a fingerprint.
pub(crate) fn point_id(library: LibraryIdentity, attachment_key: &str, fingerprint: &str, ordinal: usize) -> String {
    let name = format!(
        "{}:{}:chunk:{attachment_key}:{fingerprint}:{ordinal}",
        library.library_type.as_str(),
        library.library_id
    );
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// Deterministic point ID for element `ordinal` (an equation, figure or table) of an attachment at
/// a fingerprint.
pub(crate) fn element_point_id(
    library: LibraryIdentity,
    attachment_key: &str,
    fingerprint: &str,
    ordinal: usize,
) -> String {
    let name = format!(
        "{}:{}:element:{attachment_key}:{fingerprint}:{ordinal}",
        library.library_type.as_str(),
        library.library_id
    );
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// Deterministic point ID for page `number` (1-based) of an attachment at a fingerprint.
pub(crate) fn page_point_id(library: LibraryIdentity, attachment_key: &str, fingerprint: &str, number: u32) -> String {
    let name = format!(
        "{}:{}:page:{attachment_key}:{fingerprint}:{number}",
        library.library_type.as_str(),
        library.library_id
    );
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// Deterministic point ID for an item's document point at a fingerprint.
pub(crate) fn document_point_id(library: LibraryIdentity, item_key: &str, fingerprint: &str) -> String {
    let name = format!("{}:{}:document:{item_key}:{fingerprint}", library.library_type.as_str(), library.library_id);
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// What the `index` payload root records.
pub(crate) struct IndexStamp<'a> {
    pub(crate) fingerprint: &'a str,
    /// RFC 3339.
    pub(crate) indexed_at: &'a str,
    /// What the point cost to make ([`crate::semantic::usage::point_usage`]).
    pub(crate) usage: &'a Value,
}

/// Composes the five-root payload (`zotero.parent_item`, `zotero.attachment`,
/// `chunk`, `index`, `links`) of one chunk.
pub(crate) fn compose_payload(
    parent_item: &Value,
    attachment: &Value,
    links: &AttachmentLinks,
    chunk: &Chunk,
    count: usize,
    producer_version: Option<&str>,
    stamp: &IndexStamp<'_>,
) -> Value {
    let boxes: Vec<Value> = chunk.boxes.iter().map(|item| json!({"page": item.page, "bbox": item.bbox})).collect();
    let mut chunk_root = json!({
        "text": chunk.text,
        "heading_path": chunk.heading_path,
        "pages": chunk.pages,
        "block_types": chunk.block_types,
        "boxes": boxes,
        "ordinal": chunk.ordinal,
        "count": count,
    });
    if let Some(object) = chunk_root.as_object_mut() {
        if chunk.bibliography {
            object.insert("bibliography".into(), json!(true));
        }
        if !chunk.images.is_empty() {
            object.insert("images".into(), json!(chunk.images));
        }
        if !chunk.references.is_empty() {
            object.insert("references".into(), json!(chunk.references));
        }
        if let Some(enrichment) = chunk.enrichment.as_deref().filter(|text| !text.is_empty()) {
            object.insert("enrichment".into(), json!(enrichment));
        }
        if let Some(version) = producer_version {
            object.insert("producer_version".into(), json!(version));
        }
    }
    json!({
        "zotero": {"parent_item": parent_item, "attachment": attachment},
        "chunk": chunk_root,
        "index": attachment_index_root(Level::Chunk, parent_item, links, stamp),
        "links": links.root(&chunk.pages),
    })
}

/// The `index` root of an attachment's point at `level`.
fn attachment_index_root(level: Level, parent_item: &Value, links: &AttachmentLinks, stamp: &IndexStamp<'_>) -> Value {
    json!({
        "level": level.as_str(),
        "fingerprint": stamp.fingerprint,
        "parent_hash": parent_hash(parent_item, &links.shared()),
        "chunker_version": crate::semantic::mineru::chunker::CHUNKER_VERSION,
        "payload_version": PAYLOAD_VERSION,
        "indexed_at": stamp.indexed_at,
        "usage": stamp.usage,
    })
}

/// Composes the five-root payload (`zotero.parent_item`, `zotero.attachment`, `element`, `index`,
/// `links`) of one element; `chunk` is the chunk holding it, whose heading path it shares.
pub(crate) fn compose_element_payload(
    parent_item: &Value,
    attachment: &Value,
    links: &AttachmentLinks,
    chunk: &Chunk,
    element: &Element,
    stamp: &IndexStamp<'_>,
) -> Value {
    let mut root = json!({
        "kind": element.kind,
        "content": element.content,
        "page": element.page,
        "heading_path": chunk.heading_path,
        "chunk_ordinal": element.chunk_ordinal,
        "ordinal": element.ordinal,
    });
    if let Some(object) = root.as_object_mut() {
        for (key, value) in [
            ("label", element.label.as_deref().map(|label| json!(label))),
            ("image", element.image.as_deref().map(|image| json!(image))),
            ("bbox", element.bbox.map(|bbox| json!(bbox))),
            ("description", element.description.as_deref().filter(|text| !text.is_empty()).map(|text| json!(text))),
        ] {
            if let Some(value) = value {
                object.insert(key.into(), value);
            }
        }
    }
    let level = Level::of_element(element.kind);
    json!({
        "zotero": {"parent_item": parent_item, "attachment": attachment},
        "element": root,
        "index": attachment_index_root(level, parent_item, links, stamp),
        "links": links.root(&[element.page]),
    })
}

/// Composes the five-root payload (`zotero.parent_item`, `zotero.attachment`, `page`, `index`,
/// `links`) of one PDF page; `markdown` is the page as the page resource serves it.
pub(crate) fn compose_page_payload(
    parent_item: &Value,
    attachment: &Value,
    links: &AttachmentLinks,
    number: u32,
    markdown: &str,
    stamp: &IndexStamp<'_>,
) -> Value {
    json!({
        "zotero": {"parent_item": parent_item, "attachment": attachment},
        "page": {"number": number, "markdown": markdown},
        "index": attachment_index_root(Level::Page, parent_item, links, stamp),
        "links": links.root(&[number]),
    })
}

/// The 1-based pages a point's payload covers: `chunk.pages`, `element.page` or `page.number`.
pub(crate) fn point_pages(payload: &Value) -> Vec<u32> {
    let single = payload.pointer("/element/page").or_else(|| payload.pointer("/page/number"));
    let pages: Box<dyn Iterator<Item = &Value>> = match single {
        Some(page) => Box::new(std::iter::once(page)),
        None => Box::new(payload.pointer("/chunk/pages").and_then(Value::as_array).into_iter().flatten()),
    };
    pages.filter_map(|page| page.as_u64()?.try_into().ok()).collect()
}

/// Composes the three-root payload (`zotero.parent_item`, `index`, `links`) of an item's document
/// point. `links` is the item's `links` root (`{item}`).
pub(crate) fn compose_document_payload(parent_item: &Value, links: &Value, stamp: &IndexStamp<'_>) -> Value {
    json!({
        "zotero": {"parent_item": parent_item},
        "index": {
            "level": Level::Document.as_str(),
            "fingerprint": stamp.fingerprint,
            "parent_hash": parent_hash(parent_item, links),
            "payload_version": PAYLOAD_VERSION,
            "indexed_at": stamp.indexed_at,
            "usage": stamp.usage,
        },
        "links": links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::LazyLock;

    use crate::semantic::mineru::chunker::{BibliographyPolicy, ChunkBox};
    use crate::semantic::mineru::references::{RefKind, Reference};
    use crate::zotero::indexing_source::LibraryType;

    static CHUNKING: LazyLock<ChunkingConfig> = LazyLock::new(ChunkingConfig::default);

    fn inputs() -> FingerprintInputs<'static> {
        FingerprintInputs {
            attachment_key: "ABCD2345",
            md5: Some("0123456789abcdef0123456789abcdef"),
            mtime: Some(1_700_000_000_000),
            tier: "flash",
            ocr_mode: "auto",
            chunker_version: "1",
            chunking: &CHUNKING,
            payload_version: "1",
            enrichment: None,
            vectors: vec![json!({"name": "body", "type": "dense", "embedding": {"model": "m"}})],
        }
    }

    #[test]
    fn fingerprint_is_stable_and_covers_every_input() {
        let base = fingerprint(&inputs());
        assert_eq!(base, fingerprint(&inputs()));
        assert_eq!(base.len(), 64);
        // Golden value: changing it re-indexes every user's library.
        assert_eq!(base, "57f19c7f10d9c59b3831dce4a21803b35b5dd3817e6f3984876766ba25e33333");
        let larger = ChunkingConfig {
            target_chars: 2400,
            ..ChunkingConfig::default()
        };
        let dropping = ChunkingConfig {
            bibliography: BibliographyPolicy::Drop,
            ..ChunkingConfig::default()
        };
        let keeping = ChunkingConfig {
            drop: Vec::new(),
            ..ChunkingConfig::default()
        };
        let variants = [
            FingerprintInputs {
                attachment_key: "ZZZZ2345",
                ..inputs()
            },
            FingerprintInputs {
                md5: None,
                ..inputs()
            },
            FingerprintInputs {
                mtime: Some(1),
                ..inputs()
            },
            FingerprintInputs {
                tier: "standard",
                ..inputs()
            },
            FingerprintInputs {
                chunking: &larger,
                ..inputs()
            },
            FingerprintInputs {
                chunking: &dropping,
                ..inputs()
            },
            FingerprintInputs {
                chunking: &keeping,
                ..inputs()
            },
            FingerprintInputs {
                enrichment: Some(json!({"model": "gemma"})),
                ..inputs()
            },
            FingerprintInputs {
                ocr_mode: "ocr",
                ..inputs()
            },
            FingerprintInputs {
                chunker_version: "2",
                ..inputs()
            },
            FingerprintInputs {
                payload_version: "2",
                ..inputs()
            },
            FingerprintInputs {
                vectors: vec![json!({"name": "body", "type": "dense", "embedding": {"model": "other"}})],
                ..inputs()
            },
            FingerprintInputs {
                vectors: Vec::new(),
                ..inputs()
            },
        ];
        for variant in variants {
            assert_ne!(base, fingerprint(&variant), "{variant:?}");
        }
    }

    #[test]
    fn document_fingerprints_follow_the_metadata_and_the_vectors() {
        let inputs = |item_key, parent_hash, vectors: Vec<Value>| DocumentFingerprintInputs {
            item_key,
            parent_hash,
            payload_version: PAYLOAD_VERSION,
            vectors,
        };
        let paper = || vec![json!({"name": "paper", "fields": ["title"]})];
        let base = document_fingerprint(&inputs("ITEM0001", "h1", paper()));
        assert_eq!(base, document_fingerprint(&inputs("ITEM0001", "h1", paper())));
        assert_ne!(base, document_fingerprint(&inputs("ITEM0002", "h1", paper())));
        assert_ne!(base, document_fingerprint(&inputs("ITEM0001", "h2", paper())), "a metadata edit");
        assert_ne!(base, document_fingerprint(&inputs("ITEM0001", "h1", Vec::new())));
    }

    fn links() -> AttachmentLinks {
        AttachmentLinks::new(LibraryIdentity::new(LibraryType::Users, 42), "PARENT01", "ABCD2345")
    }

    #[test]
    fn parent_hash_ignores_key_order_and_detects_edits() {
        let hash = |parent: Value| parent_hash(&parent, &links().shared());
        let base = hash(json!({"title": "A", "nested": {"b": 1, "a": [1, 2]}, "version": 0}));
        assert_eq!(base.len(), 64);
        assert_eq!(base, hash(json!({"version": 0, "nested": {"a": [1, 2], "b": 1}, "title": "A"})));
        assert_ne!(base, hash(json!({"title": "B", "nested": {"b": 1, "a": [1, 2]}, "version": 0})));
        assert_ne!(base, hash(json!({"title": "A", "nested": {"b": 1, "a": [2, 1]}, "version": 0})));
        let group = AttachmentLinks::new(LibraryIdentity::new(LibraryType::Groups, 42), "PARENT01", "ABCD2345");
        assert_ne!(
            base,
            parent_hash(&json!({"title": "A", "nested": {"b": 1, "a": [1, 2]}, "version": 0}), &group.shared()),
            "another library identity rewrites the links"
        );
    }

    #[test]
    fn point_ids_are_deterministic_uuidv5_and_name_the_level() {
        let library = LibraryIdentity::new(LibraryType::Users, 42);
        let id = point_id(library, "ABCD2345", "deadbeef", 0);
        let expected = Uuid::new_v5(&POINT_NAMESPACE, b"users:42:chunk:ABCD2345:deadbeef:0").to_string();
        assert_eq!(id, expected);
        assert_eq!(id, point_id(library, "ABCD2345", "deadbeef", 0));
        assert_ne!(id, point_id(library, "ABCD2345", "deadbeef", 1));
        assert_ne!(id, point_id(library, "ABCD2345", "other", 0));
        assert_ne!(id, point_id(LibraryIdentity::new(LibraryType::Groups, 42), "ABCD2345", "deadbeef", 0));
        let document = document_point_id(library, "ITEM0001", "deadbeef");
        assert_eq!(document, Uuid::new_v5(&POINT_NAMESPACE, b"users:42:document:ITEM0001:deadbeef").to_string());
        assert_ne!(document, document_point_id(library, "ITEM0001", "other"));
        let element = element_point_id(library, "ABCD2345", "deadbeef", 0);
        assert_eq!(element, Uuid::new_v5(&POINT_NAMESPACE, b"users:42:element:ABCD2345:deadbeef:0").to_string());
        let page = page_point_id(library, "ABCD2345", "deadbeef", 1);
        assert_eq!(page, Uuid::new_v5(&POINT_NAMESPACE, b"users:42:page:ABCD2345:deadbeef:1").to_string());
        assert_ne!(element, id, "levels never share an ID");
    }

    fn chunk() -> Chunk {
        Chunk {
            text: "Body text.".into(),
            heading_path: vec!["2 Methods".into()],
            pages: vec![3],
            block_types: vec!["text".into(), "equation".into()],
            boxes: vec![ChunkBox {
                page: 3,
                bbox: [0.1, 0.2, 0.9, 0.3],
            }],
            images: vec!["images/eq.png".into()],
            ordinal: 1,
            bibliography: false,
            references: Vec::new(),
            enrichment: None,
            units: Vec::new(),
            elements: Vec::new(),
        }
    }

    static USAGE: LazyLock<Value> = LazyLock::new(
        || json!({"vectors": {"body": {"tokens": 412}}, "enrichment": {"input_tokens": 2100, "output_tokens": 64}}),
    );

    fn stamp() -> IndexStamp<'static> {
        IndexStamp {
            fingerprint: "deadbeef",
            indexed_at: "2026-01-02T03:04:05Z",
            usage: &USAGE,
        }
    }

    fn compose(chunk: &Chunk) -> Value {
        compose_payload(
            &json!({"key": "PARENT01", "version": 7, "title": "A Paper", "year": 2019}),
            &json!({"key": "ABCD2345", "content_type": "application/pdf"}),
            &links(),
            chunk,
            4,
            Some("4.4.6"),
            &stamp(),
        )
    }

    #[test]
    fn composed_payload_matches_snapshot() {
        insta::assert_snapshot!("point-payload", serde_json::to_string_pretty(&compose(&chunk())).expect("json"));
    }

    #[test]
    fn document_payload_matches_snapshot() {
        let links = json!({"item": "zotero://select/library/items/PARENT01"});
        let payload = compose_document_payload(
            &json!({"key": "PARENT01", "title": "A Paper", "abstractNote": "Means."}),
            &links,
            &stamp(),
        );
        assert!(payload["zotero"].get("attachment").is_none() && payload.get("chunk").is_none());
        insta::assert_snapshot!("document-point-payload", serde_json::to_string_pretty(&payload).expect("json"));
    }

    #[test]
    fn element_and_page_payloads_match_snapshots() {
        let parent = json!({"key": "PARENT01", "title": "A Paper"});
        let attachment = json!({"key": "ABCD2345", "content_type": "application/pdf"});
        let figure = Element {
            kind: RefKind::Figure,
            label: Some("5".into()),
            content: "Figure 5. Error by method.".into(),
            image: Some("images/fig5.jpg".into()),
            page: 4,
            bbox: Some([0.1, 0.2, 0.9, 0.6]),
            ordinal: 2,
            chunk_ordinal: 1,
            description: Some("Plots the error of each method.".into()),
        };
        let element = compose_element_payload(&parent, &attachment, &links(), &chunk(), &figure, &stamp());
        assert_eq!(point_pages(&element), [4]);
        insta::assert_snapshot!("element-point-payload", serde_json::to_string_pretty(&element).expect("json"));
        let page = compose_page_payload(&parent, &attachment, &links(), 7, "# Results\n\nText.", &stamp());
        assert_eq!(point_pages(&page), [7]);
        assert_eq!(point_pages(&compose(&chunk())), [3]);
        insta::assert_snapshot!("page-point-payload", serde_json::to_string_pretty(&page).expect("json"));
    }

    #[test]
    fn bibliography_flag_is_stored_only_when_true() {
        assert!(compose(&chunk())["chunk"].get("bibliography").is_none());
        let flagged = compose(&Chunk {
            bibliography: true,
            ..chunk()
        });
        assert_eq!(flagged["chunk"]["bibliography"], json!(true));
    }

    #[test]
    fn images_are_omitted_when_empty() {
        let payload = compose(&Chunk {
            images: Vec::new(),
            ..chunk()
        });
        assert!(payload["chunk"].get("images").is_none());
    }

    #[test]
    fn references_and_enrichment_are_stored_only_when_present() {
        let plain = compose(&chunk());
        assert!(plain["chunk"].get("references").is_none() && plain["chunk"].get("enrichment").is_none());
        let rich = compose(&Chunk {
            references: vec![Reference {
                kind: RefKind::Equation,
                label: "3".into(),
                page: 2,
                text: "x = y".into(),
            }],
            enrichment: Some("Defines the mean.".into()),
            ..chunk()
        });
        assert_eq!(
            rich["chunk"]["references"],
            json!([{"kind": "equation", "label": "3", "page": 2, "text": "x = y"}])
        );
        assert_eq!(rich["chunk"]["enrichment"], json!("Defines the mean."));
    }
}
