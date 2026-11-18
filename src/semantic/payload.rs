//! Provider-owned payload-part composition (the multiform Qdrant payload).
//!
//! This is the shared payload-part contract required by
//! `ocr-chunking-abstractions` ("Specialized chunks SHALL materialize as
//! provider-owned chunk payload parts" / "Chunk payload providers SHALL
//! advertise Qdrant indexes") and `qdrant-point-contract` ("V1 Payload
//! providers SHALL compose three reserved JSON roots").
//!
//! The complete Qdrant payload is an untyped JSON object composed from three
//! reserved root paths — `zotero.parent_item`, `zotero.attachment`, and
//! `chunk` — each owned by exactly one payload part. Composition is checked
//! key insertion, never recursive merge: a part's fragment is moved under its
//! root path wholesale, a duplicate root is rejected, and no provider can
//! write outside its reserved root. There is deliberately NO global
//! full-payload Rust struct and no payload-level schema registry.
//!
//! Index declarations reference the pinned `qdrant-client` field-index types
//! directly (no application mirror); providers declare, they never construct
//! clients, inspect collections, or mutate Qdrant.

use std::num::NonZeroU32;

use qdrant_client::qdrant::FieldType;

/// One of the three reserved multiform-payload root paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PayloadRoot {
    /// The Zotero-owned parent-item facts (`zotero.parent_item`).
    ZoteroParentItem,
    /// The Zotero-owned attachment facts (`zotero.attachment`).
    ZoteroAttachment,
    /// The provider/chunker-owned chunk facts (`chunk`).
    Chunk,
}

impl PayloadRoot {
    /// The absolute dotted path of this root (also the Qdrant field-path
    /// prefix for its index declarations).
    pub(crate) const fn path(self) -> &'static str {
        match self {
            Self::ZoteroParentItem => "zotero.parent_item",
            Self::ZoteroAttachment => "zotero.attachment",
            Self::Chunk => "chunk",
        }
    }

    /// The nested key segments from the payload object's root to this part's
    /// fragment (`zotero.parent_item` and `zotero.attachment` share the
    /// `zotero` intermediate object with disjoint child keys).
    const fn segments(self) -> &'static [&'static str] {
        match self {
            Self::ZoteroParentItem => &["zotero", "parent_item"],
            Self::ZoteroAttachment => &["zotero", "attachment"],
            Self::Chunk => &["chunk"],
        }
    }
}

/// One absolute Qdrant field-index declaration owned by a payload part.
///
/// Uses the pinned client's [`FieldType`] directly. Providers advertise
/// declarations; only the Qdrant integration (a later phase) executes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PayloadIndexDeclaration {
    /// The absolute dotted payload field path (e.g. `chunk.pages`).
    pub(crate) field_path: String,
    /// The pinned client's field-index schema type.
    pub(crate) field_type: FieldType,
}

impl PayloadIndexDeclaration {
    /// Create a declaration for an absolute field path.
    pub(crate) fn new(field_path: impl Into<String>, field_type: FieldType) -> Self {
        Self {
            field_path: field_path.into(),
            field_type,
        }
    }
}

/// One provider-owned payload fragment: a reserved root, the provider's
/// payload version for that root, the owned JSON object, and the index
/// declarations for fields this part owns.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PayloadPart {
    /// The reserved root this part owns.
    pub(crate) root: PayloadRoot,
    /// The provider-owned payload version for this root (non-zero by
    /// construction; a version bump marks affected point payloads stale for
    /// replacement).
    pub(crate) version: NonZeroU32,
    /// The owned JSON fragment. Always an object by construction.
    pub(crate) value: serde_json::Map<String, serde_json::Value>,
    /// Absolute field-index declarations for fields owned by this part.
    pub(crate) indexes: Vec<PayloadIndexDeclaration>,
}

impl PayloadPart {
    /// Create a validated payload part. The fragment MUST be a JSON object
    /// (`qdrant-point-contract`: "The materialization boundary SHALL require
    /// the provider-owned chunk fragment to be a JSON object"), the version
    /// is a [`NonZeroU32`] (design: "provider-owned positive u32"), and every
    /// index declaration MUST live under this part's reserved root.
    pub(crate) fn new(
        root: PayloadRoot,
        version: NonZeroU32,
        value: serde_json::Value,
        indexes: Vec<PayloadIndexDeclaration>,
    ) -> Result<Self, PayloadError> {
        let value = match value {
            serde_json::Value::Object(map) => map,
            other => {
                return Err(PayloadError::FragmentNotObject {
                    root,
                    found: kind_of(&other),
                });
            }
        };
        let root_prefix = format!("{}.", root.path());
        for declaration in &indexes {
            if declaration.field_path.is_empty() {
                return Err(PayloadError::EmptyIndexFieldPath);
            }
            if !declaration.field_path.starts_with(&root_prefix) {
                return Err(PayloadError::CrossRootDeclaration {
                    field_path: declaration.field_path.clone(),
                    root,
                });
            }
        }
        Ok(Self {
            root,
            version,
            value,
            indexes,
        })
    }
}

/// The JSON value kind of a rejected fragment (compact diagnostic; never the
/// full value).
fn kind_of(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// The object-safe composition seam over the built-in payload-part owners
/// (add-qdrant design: "PayloadPartProvider is an intentionally small
/// object-safe composition seam for the built-in Zotero and provider/chunker
/// payload owners and their test doubles").
///
/// Each owner materializes its reserved root's fragment, payload version,
/// and index declarations through this one method. It is NOT a plugin
/// registry or trait hierarchy, and implementors never gain Qdrant client
/// access — declarations are data.
pub(crate) trait PayloadPartProvider {
    /// Materialize this owner's payload part.
    fn payload_part(&self) -> Result<PayloadPart, PayloadError>;
}

/// Composition/validation failure at the payload boundary.
#[derive(Debug, thiserror::Error, PartialEq)]
pub(crate) enum PayloadError {
    /// A provider fragment was not a JSON object.
    #[error("payload fragment for root `{}` is not a JSON object: {found}", root.path())]
    FragmentNotObject {
        root: PayloadRoot,
        found: &'static str,
    },
    /// Two parts claimed the same reserved root.
    #[error("duplicate payload root `{}`", root.path())]
    DuplicateRoot {
        root: PayloadRoot,
    },
    /// An index declaration carried an empty field path.
    #[error("payload index declaration field path must not be empty")]
    EmptyIndexFieldPath,
    /// An index declaration targeted a field outside its part's reserved
    /// root.
    #[error("payload index declaration `{field_path}` lies outside its part's reserved root `{}`", root.path())]
    CrossRootDeclaration {
        field_path: String,
        root: PayloadRoot,
    },
    /// Two declarations assigned incompatible schemas to the same path.
    #[error("conflicting payload index declarations for `{field_path}`: {existing:?} vs {proposed:?}")]
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    ConflictingIndexSchema {
        field_path: String,
        existing: FieldType,
        proposed: FieldType,
    },
}

/// Compose parts into the complete multiform payload object.
///
/// Checked key insertion (never recursive merge): each part's fragment is
/// moved under its root's nested segments; an occupied leaf (duplicate root)
/// or a non-object intermediate value is a structured error. Output key order
/// is serde_json's lexicographic map order, so composition is deterministic
/// regardless of part order.
pub(crate) fn compose_payload(parts: &[PayloadPart]) -> Result<serde_json::Value, PayloadError> {
    let mut root = serde_json::Map::new();
    let mut seen_roots = std::collections::BTreeSet::new();
    for part in parts {
        if !seen_roots.insert(part.root) {
            return Err(PayloadError::DuplicateRoot {
                root: part.root,
            });
        }
        insert_at_root(&mut root, part.root.segments(), part.value.clone(), part.root)?;
    }
    Ok(serde_json::Value::Object(root))
}

/// Recursively insert a fragment at its nested segment path: the final
/// segment's key must be unoccupied, and every intermediate value must be (or
/// become) an object. The only shared intermediate (`zotero`) is always
/// created as an object here, so disjoint Zotero children compose without
/// conflict.
fn insert_at_root(
    map: &mut serde_json::Map<String, serde_json::Value>,
    segments: &[&str],
    value: serde_json::Map<String, serde_json::Value>,
    root: PayloadRoot,
) -> Result<(), PayloadError> {
    let segment = segments[0];
    if segments.len() == 1 {
        if map.contains_key(segment) {
            return Err(PayloadError::DuplicateRoot {
                root,
            });
        }
        map.insert(segment.to_string(), serde_json::Value::Object(value));
        return Ok(());
    }
    let entry = map.entry(segment.to_string()).or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let Some(child) = entry.as_object_mut() else {
        return Err(PayloadError::DuplicateRoot {
            root,
        });
    };
    insert_at_root(child, &segments[1..], value, root)
}

/// Merge the parts' index declarations into one deterministic set: identical
/// declarations deduplicate, and two declarations assigning incompatible
/// schemas to the same field path fail configuration before any collection
/// mutation (`qdrant-point-contract`).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) fn merged_index_declarations(parts: &[PayloadPart]) -> Result<Vec<PayloadIndexDeclaration>, PayloadError> {
    let mut merged: Vec<PayloadIndexDeclaration> = Vec::new();
    for part in parts {
        for declaration in &part.indexes {
            match merged.iter_mut().find(|existing| existing.field_path == declaration.field_path) {
                None => merged.push(declaration.clone()),
                Some(existing) => {
                    if existing.field_type != declaration.field_type {
                        return Err(PayloadError::ConflictingIndexSchema {
                            field_path: declaration.field_path.clone(),
                            existing: existing.field_type,
                            proposed: declaration.field_type,
                        });
                    }
                    // Identical declaration: deduplicated.
                }
            }
        }
    }
    merged.sort_by(|a, b| a.field_path.cmp(&b.field_path));
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(root: PayloadRoot, value: serde_json::Value) -> PayloadPart {
        PayloadPart::new(root, NonZeroU32::MIN, value, Vec::new()).expect("valid part")
    }

    #[test]
    fn parts_must_be_objects() {
        assert!(matches!(
            PayloadPart::new(PayloadRoot::Chunk, NonZeroU32::MIN, json!("not an object"), Vec::new()),
            Err(PayloadError::FragmentNotObject { .. })
        ));
        assert!(matches!(
            PayloadPart::new(PayloadRoot::Chunk, NonZeroU32::MIN, json!([1, 2]), Vec::new()),
            Err(PayloadError::FragmentNotObject { .. })
        ));
        assert!(PayloadPart::new(PayloadRoot::Chunk, NonZeroU32::MIN, json!({}), Vec::new()).is_ok());
    }

    #[test]
    fn cross_root_declarations_are_rejected() {
        // Provider payload versions are non-zero by construction
        // (`NonZeroU32`), so a zero version is unrepresentable.
        assert!(NonZeroU32::new(0).is_none());
        // A declaration under a foreign root is rejected.
        let cross_root = PayloadIndexDeclaration::new("zotero.parent_item.key", FieldType::Keyword);
        assert!(matches!(
            PayloadPart::new(PayloadRoot::Chunk, NonZeroU32::MIN, json!({}), vec![cross_root]),
            Err(PayloadError::CrossRootDeclaration { .. })
        ));
        // A declaration under the owning root is accepted.
        let own_root = PayloadIndexDeclaration::new("chunk.pages", FieldType::Integer);
        assert!(PayloadPart::new(PayloadRoot::Chunk, NonZeroU32::MIN, json!({}), vec![own_root]).is_ok());
    }

    #[test]
    fn composing_three_roots_builds_the_nested_zotero_object() {
        let parent = part(PayloadRoot::ZoteroParentItem, json!({ "key": "PARENT01", "title": "Paper" }));
        let attachment = part(PayloadRoot::ZoteroAttachment, json!({ "key": "ATTACH01" }));
        let chunk = part(PayloadRoot::Chunk, json!({ "content": "text", "ordinal": 0 }));
        let composed = compose_payload(&[parent, attachment, chunk]).expect("composes");
        assert_eq!(
            composed,
            json!({
                "chunk": { "content": "text", "ordinal": 0 },
                "zotero": {
                    "attachment": { "key": "ATTACH01" },
                    "parent_item": { "key": "PARENT01", "title": "Paper" },
                },
            })
        );
    }

    #[test]
    fn duplicate_roots_are_rejected_regardless_of_order() {
        let a = part(PayloadRoot::Chunk, json!({ "content": "a" }));
        let b = part(PayloadRoot::Chunk, json!({ "content": "b" }));
        assert!(matches!(compose_payload(&[a.clone(), b.clone()]), Err(PayloadError::DuplicateRoot { .. })));
        assert!(matches!(compose_payload(&[b, a]), Err(PayloadError::DuplicateRoot { .. })));
    }

    #[test]
    fn zotero_siblings_share_the_intermediate_object_without_conflict() {
        let parent = part(PayloadRoot::ZoteroParentItem, json!({ "title": "Paper" }));
        let attachment = part(PayloadRoot::ZoteroAttachment, json!({ "linkMode": "imported_file" }));
        let composed = compose_payload(&[parent, attachment]).expect("siblings compose");
        assert_eq!(
            composed,
            json!({
                "zotero": {
                    "attachment": { "linkMode": "imported_file" },
                    "parent_item": { "title": "Paper" },
                }
            })
        );
    }

    #[test]
    fn empty_parts_compose_to_an_empty_object() {
        assert_eq!(compose_payload(&[]).expect("empty"), json!({}));
    }

    #[test]
    fn identical_declarations_dedupe_and_conflicts_fail() {
        let chunk = PayloadPart::new(
            PayloadRoot::Chunk,
            NonZeroU32::MIN,
            json!({}),
            vec![
                PayloadIndexDeclaration::new("chunk.pages", FieldType::Integer),
                PayloadIndexDeclaration::new("chunk.node_types", FieldType::Keyword),
            ],
        )
        .expect("part");
        let chunk_again = PayloadPart::new(
            PayloadRoot::Chunk,
            NonZeroU32::MIN,
            json!({}),
            vec![PayloadIndexDeclaration::new("chunk.pages", FieldType::Integer)],
        )
        .expect("part");
        // Identical declarations deduplicate.
        let merged = merged_index_declarations(&[chunk.clone(), chunk_again]).expect("merges");
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].field_path, "chunk.node_types");
        assert_eq!(merged[1].field_path, "chunk.pages");
        // An incompatible schema for the same path fails configuration.
        let conflicting = PayloadPart::new(
            PayloadRoot::Chunk,
            NonZeroU32::MIN,
            json!({}),
            vec![PayloadIndexDeclaration::new("chunk.pages", FieldType::Keyword)],
        )
        .expect("part");
        assert!(matches!(
            merged_index_declarations(&[chunk, conflicting]),
            Err(PayloadError::ConflictingIndexSchema { .. })
        ));
    }

    #[test]
    fn empty_index_field_paths_are_rejected_at_part_construction() {
        assert!(matches!(
            PayloadPart::new(
                PayloadRoot::Chunk,
                NonZeroU32::MIN,
                json!({}),
                vec![PayloadIndexDeclaration::new("", FieldType::Keyword)]
            ),
            Err(PayloadError::EmptyIndexFieldPath)
        ));
    }
}
