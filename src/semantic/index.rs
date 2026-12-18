//! Pure indexing functions: attachment fingerprints, point IDs and point payloads.
//!
//! No I/O lives here; sync passes in everything (including the timestamp) so
//! outputs are deterministic and snapshot-testable.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::semantic::embedding::EmbedPart;
use crate::semantic::links::AttachmentLinks;
use crate::semantic::mineru::chunker::{Chunk, ChunkingConfig};
use crate::zotero::indexing_source::LibraryIdentity;

/// Bumped whenever the payload layout changes in a way that needs a re-index.
pub(crate) const PAYLOAD_VERSION: &str = "4";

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
    pub(crate) tier: &'a str,
    pub(crate) ocr_mode: &'a str,
    pub(crate) chunker_version: &'a str,
    pub(crate) chunking: &'a ChunkingConfig,
    pub(crate) payload_version: &'a str,
    pub(crate) embedding_base_url: &'a str,
    pub(crate) embedding_model: &'a str,
    pub(crate) dimensions: usize,
    pub(crate) document_prefix: &'a str,
    pub(crate) embed_parts: &'a [EmbedPart],
    /// The enrichment settings, or null while enrichment is disabled.
    pub(crate) enrichment: Option<Value>,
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

/// Lowercase-hex SHA-256 over the canonical JSON (sorted keys) of the projected parent payload
/// together with the attachment's shared links (`links.item`, `links.pdf`). It detects parent
/// edits even where Zotero reports `version: 0` (local, unsynced libraries), and points written
/// before links existed or under another library identity.
pub(crate) fn parent_hash(parent_item: &Value, links: &AttachmentLinks) -> String {
    let hashed = json!({"parent_item": parent_item, "links": links.shared()});
    // Serializing a JSON value cannot fail.
    let canonical = serde_json::to_vec(&sorted(&hashed)).unwrap_or_default();
    hex::encode(Sha256::digest(canonical))
}

/// Deterministic point ID for chunk `ordinal` of an attachment at a fingerprint.
pub(crate) fn point_id(library: LibraryIdentity, attachment_key: &str, fingerprint: &str, ordinal: usize) -> String {
    let name =
        format!("{}:{}:{attachment_key}:{fingerprint}:{ordinal}", library.library_type.as_str(), library.library_id);
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes()).to_string()
}

/// The text sent to the embedding endpoint for one chunk: the configured parts in fixed order
/// (title, headings, enrichment, references), each on its own line when non-empty, then a blank
/// line and the chunk text, behind the document prefix.
pub(crate) fn document_text(document_prefix: &str, title: &str, parts: &[EmbedPart], chunk: &Chunk) -> String {
    let mut lines: Vec<String> = Vec::new();
    if parts.contains(&EmbedPart::Title) && !title.trim().is_empty() {
        lines.push(title.trim().to_owned());
    }
    if parts.contains(&EmbedPart::Headings) && !chunk.heading_path.is_empty() {
        lines.push(chunk.heading_path.join(" > "));
    }
    if parts.contains(&EmbedPart::Enrichment)
        && let Some(enrichment) = chunk.enrichment.as_deref().map(str::trim).filter(|text| !text.is_empty())
    {
        lines.push(enrichment.to_owned());
    }
    if parts.contains(&EmbedPart::References) {
        lines.extend(chunk.references.iter().map(|reference| reference.line()));
    }
    if lines.is_empty() {
        format!("{document_prefix}{}", chunk.text)
    } else {
        format!("{document_prefix}{}\n\n{}", lines.join("\n"), chunk.text)
    }
}

/// What the `index` payload root records.
pub(crate) struct IndexStamp<'a> {
    pub(crate) fingerprint: &'a str,
    pub(crate) chunker_version: &'a str,
    pub(crate) embedding_model: &'a str,
    /// RFC 3339.
    pub(crate) indexed_at: &'a str,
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
        "index": {
            "fingerprint": stamp.fingerprint,
            "parent_hash": parent_hash(parent_item, links),
            "chunker_version": stamp.chunker_version,
            "payload_version": PAYLOAD_VERSION,
            "embedding_model": stamp.embedding_model,
            "indexed_at": stamp.indexed_at,
        },
        "links": links.root(&chunk.pages),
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
    const PARTS: [EmbedPart; 3] = [EmbedPart::Title, EmbedPart::Headings, EmbedPart::Enrichment];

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
            embedding_base_url: "http://localhost:11434/v1",
            embedding_model: "nomic-embed-text",
            dimensions: 768,
            document_prefix: "",
            embed_parts: &PARTS,
            enrichment: None,
        }
    }

    #[test]
    fn fingerprint_is_stable_and_covers_every_input() {
        let base = fingerprint(&inputs());
        assert_eq!(base, fingerprint(&inputs()));
        assert_eq!(base.len(), 64);
        // Golden value: changing it re-indexes every user's library.
        assert_eq!(base, "f3826a103d48a59f1af578f34fdf96ae8993c486af22b49981ddd9ddd2157cb0");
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
                embed_parts: &[EmbedPart::Title],
                ..inputs()
            },
            FingerprintInputs {
                embed_parts: &[EmbedPart::Title, EmbedPart::Headings, EmbedPart::Enrichment, EmbedPart::References],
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

    fn links() -> AttachmentLinks {
        AttachmentLinks::new(LibraryIdentity::new(LibraryType::Users, 42), "PARENT01", "ABCD2345")
    }

    #[test]
    fn parent_hash_ignores_key_order_and_detects_edits() {
        let hash = |parent: Value| parent_hash(&parent, &links());
        let base = hash(json!({"title": "A", "nested": {"b": 1, "a": [1, 2]}, "version": 0}));
        assert_eq!(base.len(), 64);
        assert_eq!(base, hash(json!({"version": 0, "nested": {"a": [1, 2], "b": 1}, "title": "A"})));
        assert_ne!(base, hash(json!({"title": "B", "nested": {"b": 1, "a": [1, 2]}, "version": 0})));
        assert_ne!(base, hash(json!({"title": "A", "nested": {"b": 1, "a": [2, 1]}, "version": 0})));
        let group = AttachmentLinks::new(LibraryIdentity::new(LibraryType::Groups, 42), "PARENT01", "ABCD2345");
        assert_ne!(
            base,
            parent_hash(&json!({"title": "A", "nested": {"b": 1, "a": [1, 2]}, "version": 0}), &group),
            "another library identity rewrites the links"
        );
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
            references: Vec::new(),
            enrichment: None,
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

    #[test]
    fn document_text_composes_the_configured_parts_in_fixed_order() {
        let rich = Chunk {
            heading_path: vec!["2 Methods".into(), "2.1 Data".into()],
            references: vec![Reference {
                kind: RefKind::Equation,
                label: "3".into(),
                page: 2,
                text: "x = y".into(),
            }],
            enrichment: Some("Defines the mean.".into()),
            ..chunk()
        };
        let all = [EmbedPart::References, EmbedPart::Enrichment, EmbedPart::Headings, EmbedPart::Title];
        assert_eq!(
            document_text("passage: ", "A Paper", &all, &rich),
            "passage: A Paper\n2 Methods > 2.1 Data\nDefines the mean.\nEquation (3): x = y\n\nBody text."
        );
        assert_eq!(
            document_text("", "A Paper", &[EmbedPart::Title, EmbedPart::Headings], &rich),
            "A Paper\n2 Methods > 2.1 Data\n\nBody text."
        );
        assert_eq!(document_text("", "A Paper", &PARTS, &chunk()), "A Paper\n2 Methods\n\nBody text.");
        assert_eq!(document_text("", "A Paper", &[], &rich), "Body text.", "no parts: the chunk text alone");
        let bare = Chunk {
            heading_path: Vec::new(),
            ..chunk()
        };
        assert_eq!(document_text("", "A Paper", &PARTS, &bare), "A Paper\n\nBody text.");
        assert_eq!(document_text("", " ", &PARTS, &bare), "Body text.");
    }
}
