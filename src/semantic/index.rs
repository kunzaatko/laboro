//! Pure indexing functions: attachment fingerprints, point IDs and point payloads.
//!
//! No I/O lives here; sync passes in everything (including the timestamp) so
//! outputs are deterministic and snapshot-testable.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::semantic::mineru::chunker::{Chunk, embed_text};
use crate::zotero::indexing_source::LibraryIdentity;

/// Bumped whenever the payload layout changes in a way that needs a re-index.
pub(crate) const PAYLOAD_VERSION: &str = "3";

/// Fixed application namespace for UUIDv5 point IDs. Never change it.
const POINT_NAMESPACE: Uuid = Uuid::from_u128(0x6f1b_5c2e_8a4d_4f3b_9c71_2d5e_0a7b_4c19);

/// Everything that makes an attachment's indexed points stale when it changes.
/// Parent-item metadata is deliberately absent. Field order is the canonical
/// JSON order and must not change.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FingerprintInputs<'a> {
    pub(crate) attachment_key: &'a str,
    pub(crate) md5: Option<&'a str>,
    pub(crate) mtime: Option<u64>,
    pub(crate) tier: Option<&'a str>,
    pub(crate) ocr_mode: &'a str,
    pub(crate) chunker_version: &'a str,
    pub(crate) payload_version: &'a str,
    pub(crate) embedding_base_url: &'a str,
    pub(crate) embedding_model: &'a str,
    pub(crate) dimensions: usize,
    pub(crate) document_prefix: &'a str,
}

/// Lowercase-hex SHA-256 over the canonical JSON of the inputs.
pub(crate) fn fingerprint(inputs: &FingerprintInputs<'_>) -> String {
    // Serializing strings, numbers and options into JSON cannot fail.
    let canonical = serde_json::to_vec(inputs).unwrap_or_default();
    hex::encode(Sha256::digest(canonical))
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

/// Lowercase-hex SHA-256 over the canonical JSON (sorted keys) of the projected parent payload.
/// It detects parent edits even where Zotero reports `version: 0` (local, unsynced libraries).
pub(crate) fn parent_hash(parent_item: &Value) -> String {
    // Serializing a JSON value cannot fail.
    let canonical = serde_json::to_vec(&sorted(parent_item)).unwrap_or_default();
    hex::encode(Sha256::digest(canonical))
}

/// Deterministic point ID for chunk `ordinal` of an attachment at a fingerprint.
pub(crate) fn point_id(library: LibraryIdentity, attachment_key: &str, fingerprint: &str, ordinal: usize) -> String {
    let name =
        format!("{}:{}:{attachment_key}:{fingerprint}:{ordinal}", library.library_type.as_str(), library.library_id);
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// The text sent to the embedding endpoint for one chunk.
pub(crate) fn document_text(document_prefix: &str, title: &str, chunk: &Chunk) -> String {
    format!("{document_prefix}{}", embed_text(title, chunk))
}

/// What the `index` payload root records.
pub(crate) struct IndexStamp<'a> {
    pub(crate) fingerprint: &'a str,
    pub(crate) chunker_version: &'a str,
    pub(crate) embedding_model: &'a str,
    /// RFC 3339.
    pub(crate) indexed_at: &'a str,
}

/// Composes the four-root payload (`zotero.parent_item`, `zotero.attachment`,
/// `chunk`, `index`) of one chunk.
pub(crate) fn compose_payload(
    parent_item: &Value,
    attachment: &Value,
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
        if let Some(version) = producer_version {
            object.insert("producer_version".into(), json!(version));
        }
    }
    json!({
        "zotero": {"parent_item": parent_item, "attachment": attachment},
        "chunk": chunk_root,
        "index": {
            "fingerprint": stamp.fingerprint,
            "parent_hash": parent_hash(parent_item),
            "chunker_version": stamp.chunker_version,
            "payload_version": PAYLOAD_VERSION,
            "embedding_model": stamp.embedding_model,
            "indexed_at": stamp.indexed_at,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::chunker::ChunkBox;
    use crate::zotero::indexing_source::LibraryType;

    fn inputs() -> FingerprintInputs<'static> {
        FingerprintInputs {
            attachment_key: "ABCD2345",
            md5: Some("0123456789abcdef0123456789abcdef"),
            mtime: Some(1_700_000_000_000),
            tier: Some("flash"),
            ocr_mode: "auto",
            chunker_version: "1",
            payload_version: "1",
            embedding_base_url: "http://localhost:11434/v1",
            embedding_model: "nomic-embed-text",
            dimensions: 768,
            document_prefix: "",
        }
    }

    #[test]
    fn fingerprint_is_stable_and_covers_every_input() {
        let base = fingerprint(&inputs());
        assert_eq!(base, fingerprint(&inputs()));
        assert_eq!(base.len(), 64);
        // Golden value: changing it re-indexes every user's library.
        assert_eq!(base, "c8571a1c14707906bb897cbcb5fe888a033c16faf7c269beaf9a54b0a1d3c93c");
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
                tier: None,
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
                embedding_base_url: "http://other/v1",
                ..inputs()
            },
            FingerprintInputs {
                embedding_model: "other",
                ..inputs()
            },
            FingerprintInputs {
                dimensions: 1024,
                ..inputs()
            },
            FingerprintInputs {
                document_prefix: "passage: ",
                ..inputs()
            },
        ];
        for variant in variants {
            assert_ne!(base, fingerprint(&variant), "{variant:?}");
        }
    }

    #[test]
    fn parent_hash_ignores_key_order_and_detects_edits() {
        let base = parent_hash(&json!({"title": "A", "nested": {"b": 1, "a": [1, 2]}, "version": 0}));
        assert_eq!(base.len(), 64);
        assert_eq!(base, parent_hash(&json!({"version": 0, "nested": {"a": [1, 2], "b": 1}, "title": "A"})));
        assert_ne!(base, parent_hash(&json!({"title": "B", "nested": {"b": 1, "a": [1, 2]}, "version": 0})));
        assert_ne!(base, parent_hash(&json!({"title": "A", "nested": {"b": 1, "a": [2, 1]}, "version": 0})));
    }

    #[test]
    fn point_ids_are_deterministic_uuidv5() {
        let library = LibraryIdentity::new(LibraryType::Users, 42);
        let id = point_id(library, "ABCD2345", "deadbeef", 0);
        assert_eq!(id, "42c43da3-cfbb-5829-b6e9-a57763e6c142", "golden value, never change");
        assert_eq!(id, point_id(library, "ABCD2345", "deadbeef", 0));
        assert_ne!(id, point_id(library, "ABCD2345", "deadbeef", 1));
        assert_ne!(id, point_id(library, "ABCD2345", "other", 0));
        assert_ne!(id, point_id(LibraryIdentity::new(LibraryType::Groups, 42), "ABCD2345", "deadbeef", 0));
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
        }
    }

    fn compose(chunk: &Chunk) -> Value {
        compose_payload(
            &json!({"key": "PARENT01", "version": 7, "title": "A Paper", "year": 2019}),
            &json!({"key": "ABCD2345", "content_type": "application/pdf"}),
            chunk,
            4,
            Some("4.4.6"),
            &IndexStamp {
                fingerprint: "deadbeef",
                chunker_version: "1",
                embedding_model: "nomic-embed-text",
                indexed_at: "2026-01-02T03:04:05Z",
            },
        )
    }

    #[test]
    fn composed_payload_matches_snapshot() {
        insta::assert_snapshot!("point-payload", serde_json::to_string_pretty(&compose(&chunk())).expect("json"));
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
    fn document_text_prepends_the_prefix_to_the_contextual_text() {
        assert_eq!(document_text("passage: ", "A Paper", &chunk()), "passage: A Paper\n2 Methods\n\nBody text.");
        assert_eq!(
            document_text(
                "",
                "",
                &Chunk {
                    heading_path: Vec::new(),
                    ..chunk()
                }
            ),
            "Body text."
        );
    }
}
