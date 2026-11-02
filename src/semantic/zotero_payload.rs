//! Zotero-owned payload parts for the multiform Qdrant payload.
//!
//! Materializes the `zotero.parent_item` and `zotero.attachment` roots from
//! the curated source contracts ([`ResolvedParentItem`]'s
//! [`ParentPayloadFields`] and [`ResolvedAttachmentTarget`]). Field casing,
//! types, cardinalities, and the omission policy follow the versioned V1
//! `zotero-indexing-source-contract` payload table exactly: Zotero source
//! casing is preserved; absent/null values, empty strings, empty arrays, and
//! empty objects are omitted while explicit `false` and numeric zero are
//! preserved. Operational freshness values (md5, mtime, byte length, source
//! kind, source object version, Zotero-Server-ID) are ledger/source values
//! and never appear here.
//!
//! Both parts live under `semantic` (not the Zotero capability) because the
//! Qdrant payload is a semantic-capability contract; the Zotero capability
//! supplies the curated values through its concrete contracts.

#![allow(dead_code, reason = "Phase-4 payload parts consumed by pipeline orchestration phases")]

use std::num::NonZeroU32;

use qdrant_client::qdrant::FieldType;

use crate::semantic::payload::{PayloadError, PayloadIndexDeclaration, PayloadPart, PayloadPartProvider, PayloadRoot};
use crate::zotero::indexing_source::{
    CollectionMembership, CuratedCreator, CuratedLink, CuratedTag, ResolvedAttachmentTarget, ResolvedParentItem,
};

/// The V1 Zotero payload version (both roots). A bump marks affected point
/// payloads stale for deterministic replacement.
pub(crate) const ZOTERO_PAYLOAD_VERSION: NonZeroU32 = NonZeroU32::MIN;

/// Materialize the `zotero.parent_item` payload part from a resolved parent.
pub(crate) fn parent_item_part(parent: &ResolvedParentItem) -> Result<PayloadPart, PayloadError> {
    let fields = &parent.payload;
    let mut object = serde_json::Map::new();
    put_optional(&mut object, "key", fields.key.clone());
    put_optional(&mut object, "itemType", fields.item_type.clone());
    put_optional(&mut object, "title", fields.title.clone());
    put_optional(&mut object, "abstractNote", fields.abstract_note.clone());
    put_optional(&mut object, "shortTitle", fields.short_title.clone());
    put_optional(&mut object, "publicationTitle", fields.publication_title.clone());
    put_optional(&mut object, "bookTitle", fields.book_title.clone());
    put_optional(&mut object, "conferenceName", fields.conference_name.clone());
    put_optional(&mut object, "proceedingsTitle", fields.proceedings_title.clone());
    put_optional(&mut object, "university", fields.university.clone());
    put_optional(&mut object, "publisher", fields.publisher.clone());
    put_optional(&mut object, "place", fields.place.clone());
    put_optional(&mut object, "date", fields.date.clone());
    put_optional(&mut object, "language", fields.language.clone());
    put_optional(&mut object, "volume", fields.volume.clone());
    put_optional(&mut object, "issue", fields.issue.clone());
    put_optional(&mut object, "pages", fields.pages.clone());
    put_optional(&mut object, "edition", fields.edition.clone());
    put_optional(&mut object, "series", fields.series.clone());
    put_optional(&mut object, "seriesTitle", fields.series_title.clone());
    put_optional(&mut object, "DOI", fields.doi.clone());
    put_optional(&mut object, "ISBN", fields.isbn.clone());
    put_optional(&mut object, "ISSN", fields.issn.clone());
    put_optional(&mut object, "url", fields.url.clone());
    put_optional(&mut object, "rights", fields.rights.clone());
    put_optional(&mut object, "archive", fields.archive.clone());
    put_optional(&mut object, "archiveLocation", fields.archive_location.clone());
    put_optional(&mut object, "callNumber", fields.call_number.clone());
    put_optional(&mut object, "libraryCatalog", fields.library_catalog.clone());
    put_optional(&mut object, "extra", fields.extra.clone());
    put_optional(&mut object, "version", fields.version);
    put_optional(&mut object, "dateAdded", fields.date_added.clone());
    put_optional(&mut object, "dateModified", fields.date_modified.clone());
    put_array(&mut object, "creators", fields.creators.iter().map(creator_value).collect());
    put_array(&mut object, "tags", fields.tags.iter().map(tag_value).collect());
    put_array(&mut object, "collections", fields.collections.iter().map(membership_value).collect());
    put_object(&mut object, "relations", relations_value(&fields.relations));
    let mut links = serde_json::Map::new();
    if let Some(self_link) = &fields.links_self {
        links.insert("self".to_string(), link_value(self_link));
    }
    if let Some(alternate) = &fields.links_alternate {
        links.insert("alternate".to_string(), link_value(alternate));
    }
    put_object(&mut object, "links", links);
    PayloadPart::new(
        PayloadRoot::ZoteroParentItem,
        ZOTERO_PAYLOAD_VERSION,
        serde_json::Value::Object(object),
        parent_index_declarations(),
    )
}

/// Materialize the `zotero.attachment` payload part from a resolved
/// attachment target.
///
/// The V1 attachment table also permits `title`, `charset`, `dateAdded`,
/// `dateModified`, `tags`, `relations`, and `links`, but the curated source
/// contract (`ResolvedAttachmentTarget`) does not yet carry those values; they
/// are omitted (the omission policy permits absent values) until the source
/// contract plumbs them — see the Phase-4 remediation record for the deferral.
pub(crate) fn attachment_part(target: &ResolvedAttachmentTarget) -> Result<PayloadPart, PayloadError> {
    let mut object = serde_json::Map::new();
    put_optional(&mut object, "key", Some(target.key.clone()));
    put_optional(&mut object, "parentItem", Some(target.parent_key.clone()));
    // Zotero attachment items always serialize `itemType: "attachment"` —
    // the stable source value for every attachment target.
    put_optional(&mut object, "itemType", Some("attachment".to_string()));
    put_optional(&mut object, "linkMode", target.link_mode.clone());
    put_optional(&mut object, "contentType", target.media.declared.clone());
    put_optional(&mut object, "filename", target.filename.clone());
    put_optional(&mut object, "version", Some(target.version.0));
    PayloadPart::new(
        PayloadRoot::ZoteroAttachment,
        ZOTERO_PAYLOAD_VERSION,
        serde_json::Value::Object(object),
        attachment_index_declarations(),
    )
}

/// The parent-scoped subset of the Zotero payload provider's initial index
/// declarations (`qdrant-point-contract`): keyword indexes for the parent
/// key, `itemType`, `tags.tag`, `collections.name`, `collections.path`, and
/// `creators.lastName`.
fn parent_index_declarations() -> Vec<PayloadIndexDeclaration> {
    [
        ("zotero.parent_item.key", FieldType::Keyword),
        ("zotero.parent_item.itemType", FieldType::Keyword),
        ("zotero.parent_item.tags.tag", FieldType::Keyword),
        ("zotero.parent_item.collections.name", FieldType::Keyword),
        ("zotero.parent_item.collections.path", FieldType::Keyword),
        ("zotero.parent_item.creators.lastName", FieldType::Keyword),
    ]
    .into_iter()
    .map(|(path, kind)| PayloadIndexDeclaration::new(path, kind))
    .collect()
}

/// The attachment-scoped subset of the initial Zotero index declarations:
/// keyword indexes for the attachment key, `contentType`, and `linkMode`.
fn attachment_index_declarations() -> Vec<PayloadIndexDeclaration> {
    [
        ("zotero.attachment.key", FieldType::Keyword),
        ("zotero.attachment.contentType", FieldType::Keyword),
        ("zotero.attachment.linkMode", FieldType::Keyword),
    ]
    .into_iter()
    .map(|(path, kind)| PayloadIndexDeclaration::new(path, kind))
    .collect()
}

/// The Zotero payload owners implement the object-safe composition seam so
/// orchestration can collect parts (and their declarations) uniformly.
impl PayloadPartProvider for ResolvedParentItem {
    fn payload_part(&self) -> Result<PayloadPart, PayloadError> {
        parent_item_part(self)
    }
}

impl PayloadPartProvider for ResolvedAttachmentTarget {
    fn payload_part(&self) -> Result<PayloadPart, PayloadError> {
        attachment_part(self)
    }
}

// ---------------------------------------------------------------------------
// Omission-policy helpers
// ---------------------------------------------------------------------------

/// Insert an optional value, applying the omission policy: absent values,
/// empty strings, empty arrays, and empty objects are omitted while explicit
/// `false` and numeric zero are preserved.
fn put_optional<T: Into<serde_json::Value>>(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<T>,
) {
    if let Some(value) = value {
        let value = value.into();
        if !is_omittable(&value) {
            object.insert(key.to_string(), value);
        }
    }
}

/// Insert an array-valued field, omitting empty arrays.
fn put_array(object: &mut serde_json::Map<String, serde_json::Value>, key: &str, mut values: Vec<serde_json::Value>) {
    // Drop entries the omission policy removes (e.g. creators without any
    // name form) before deciding emptiness.
    values.retain(|value| !is_omittable(value));
    if values.is_empty() {
        return;
    }
    object.insert(key.to_string(), serde_json::Value::Array(values));
}

/// Insert an object-valued field, omitting empty objects.
fn put_object(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: serde_json::Map<String, serde_json::Value>,
) {
    if value.is_empty() {
        return;
    }
    object.insert(key.to_string(), serde_json::Value::Object(value));
}

/// Whether a value is subject to the omission policy: `null`, empty string,
/// empty array, or empty object. Explicit `false` and numeric zero are NOT
/// omittable.
fn is_omittable(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(text) => text.is_empty(),
        serde_json::Value::Array(items) => items.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn creator_value(creator: &CuratedCreator) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    put_optional(&mut object, "creatorType", Some(creator.creator_type.clone()));
    put_optional(&mut object, "firstName", creator.first_name.clone());
    put_optional(&mut object, "lastName", creator.last_name.clone());
    put_optional(&mut object, "name", creator.name.clone());
    serde_json::Value::Object(object)
}

fn tag_value(tag: &CuratedTag) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    put_optional(&mut object, "tag", Some(tag.tag.clone()));
    put_optional(&mut object, "type", tag.tag_type);
    serde_json::Value::Object(object)
}

fn membership_value(membership: &CollectionMembership) -> serde_json::Value {
    serde_json::json!({ "name": membership.name, "path": membership.path })
}

fn relations_value(relations: &[(String, Vec<String>)]) -> serde_json::Map<String, serde_json::Value> {
    let mut object = serde_json::Map::new();
    for (predicate, values) in relations {
        // Values are already sorted distinct; empty value lists are omitted.
        if !values.is_empty() {
            object
                .insert(predicate.clone(), serde_json::Value::Array(values.iter().cloned().map(Into::into).collect()));
        }
    }
    object
}

fn link_value(link: &CuratedLink) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    put_optional(&mut object, "href", Some(link.href.clone()));
    put_optional(&mut object, "type", link.link_type.clone());
    serde_json::Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::indexing_source::{
        AttachmentFreshnessIdentity, AttachmentMediaType, AttachmentSource, LibraryIdentity, LibraryType,
        ObjectVersion, ObservationSource, ParentPayloadFields, ZoteroObservationIdentity,
    };
    use serde_json::json;

    fn library() -> LibraryIdentity {
        LibraryIdentity::new(LibraryType::Users, 42)
    }

    fn observation() -> ZoteroObservationIdentity {
        ZoteroObservationIdentity::new(ObservationSource::Local, Some(ObjectVersion(7)), None)
    }

    fn freshness() -> AttachmentFreshnessIdentity {
        AttachmentFreshnessIdentity::new(library(), "ATTACH01", "Report.pdf", None, None, None).expect("freshness")
    }

    fn parent(fields: ParentPayloadFields) -> ResolvedParentItem {
        ResolvedParentItem::new("PARENT01".to_string(), ObjectVersion(12), observation(), fields, None)
    }

    fn target() -> ResolvedAttachmentTarget {
        ResolvedAttachmentTarget::new(
            library(),
            "ATTACH01".to_string(),
            "PARENT01".to_string(),
            ObjectVersion(3),
            observation(),
            AttachmentMediaType::from_declared(Some("application/pdf")),
            Some("Report.pdf".to_string()),
            None,
            None,
            None,
            Some("imported_file".to_string()),
            AttachmentSource::WebBinary {
                filename: Some("Report.pdf".to_string()),
                content_type: Some("application/pdf".to_string()),
                byte_length: Some(2048),
            },
        )
        .expect("target")
    }

    #[test]
    fn parent_part_preserves_zotero_casing_and_omits_empty_values() {
        let fields = ParentPayloadFields {
            key: Some("PARENT01".to_string()),
            item_type: Some("journalArticle".to_string()),
            title: Some("Deep Learning".to_string()),
            abstract_note: Some("".to_string()), // empty string: omitted
            version: Some(12),
            doi: Some("10.1000/xyz".to_string()),
            creators: vec![
                CuratedCreator {
                    creator_type: "author".to_string(),
                    first_name: Some("Ada".to_string()),
                    last_name: Some("Lovelace".to_string()),
                    name: None,
                },
                CuratedCreator {
                    creator_type: "author".to_string(),
                    first_name: None,
                    last_name: None,
                    name: Some("Institutional Author".to_string()),
                },
            ],
            tags: vec![
                CuratedTag {
                    tag: "ml".to_string(),
                    tag_type: Some(1),
                },
                CuratedTag {
                    tag: "".to_string(), // empty tag string: entry becomes {} -> omitted
                    tag_type: None,
                },
            ],
            collections: vec![CollectionMembership::new("Papers".to_string(), "Research / Papers".to_string())],
            ..ParentPayloadFields::default()
        };
        let part = parent_item_part(&parent(fields)).expect("part");
        assert_eq!(part.root, PayloadRoot::ZoteroParentItem);
        assert_eq!(part.version, NonZeroU32::MIN);
        let value = serde_json::Value::Object(part.value.clone());
        assert_eq!(
            value,
            json!({
                "key": "PARENT01",
                "itemType": "journalArticle",
                "title": "Deep Learning",
                "version": 12,
                "DOI": "10.1000/xyz",
                "creators": [
                    { "creatorType": "author", "firstName": "Ada", "lastName": "Lovelace" },
                    { "creatorType": "author", "name": "Institutional Author" },
                ],
                "tags": [ { "tag": "ml", "type": 1 } ],
                "collections": [ { "name": "Papers", "path": "Research / Papers" } ],
            })
        );
        // Zotero source casing is preserved exactly.
        assert!(!part.value.contains_key("abstractNote"));
        assert!(part.value.contains_key("itemType"));
    }

    #[test]
    fn parent_part_keeps_explicit_false_and_zero() {
        // `false`/`0` are NOT omittable values — but the current curated
        // field set has no boolean/zero-able fields; the policy is pinned by
        // the scalar omission helper instead.
        let mut object = serde_json::Map::new();
        put_optional(&mut object, "zero", Some(0u64));
        put_optional(&mut object, "flag", Some(false));
        put_optional(&mut object, "empty", Some("".to_string()));
        assert_eq!(serde_json::Value::Object(object), json!({ "zero": 0, "flag": false }));
    }

    #[test]
    fn attachment_part_omits_operational_freshness_and_source_facts() {
        let part = attachment_part(&target()).expect("part");
        assert_eq!(part.root, PayloadRoot::ZoteroAttachment);
        let value = serde_json::Value::Object(part.value.clone());
        assert_eq!(
            value,
            json!({
                "key": "ATTACH01",
                "parentItem": "PARENT01",
                "itemType": "attachment",
                "linkMode": "imported_file",
                "contentType": "application/pdf",
                "filename": "Report.pdf",
                "version": 3,
            })
        );
        // Operational freshness/source values never appear.
        for forbidden in ["md5", "mtime", "byteLength", "source", "serverId", "path"] {
            assert!(!part.value.contains_key(forbidden), "{forbidden} must not appear in the payload");
        }
    }

    #[test]
    fn zotero_parts_carry_their_scoped_index_declarations() {
        let parent_part = parent_item_part(&parent(ParentPayloadFields::default())).expect("part");
        let parent_paths: Vec<&str> = parent_part.indexes.iter().map(|d| d.field_path.as_str()).collect();
        // A part's own declarations keep their spec order (only the merged
        // set is sorted).
        assert_eq!(
            parent_paths,
            vec![
                "zotero.parent_item.key",
                "zotero.parent_item.itemType",
                "zotero.parent_item.tags.tag",
                "zotero.parent_item.collections.name",
                "zotero.parent_item.collections.path",
                "zotero.parent_item.creators.lastName",
            ]
        );
        let attachment_part = attachment_part(&target()).expect("part");
        let attachment_paths: Vec<&str> = attachment_part.indexes.iter().map(|d| d.field_path.as_str()).collect();
        assert_eq!(
            attachment_paths,
            vec!["zotero.attachment.key", "zotero.attachment.contentType", "zotero.attachment.linkMode"]
        );
        // Merging declarations from the materialized parts reaches the full
        // nine-path contract set (the wiring the standalone list used to miss).
        let merged =
            crate::semantic::payload::merged_index_declarations(&[parent_part, attachment_part]).expect("merges");
        assert_eq!(merged.len(), 9);
        assert!(merged.iter().all(|d| d.field_type == FieldType::Keyword));
        // The seam materializes the same parts.
        assert_eq!(
            parent(ParentPayloadFields::default()).payload_part().expect("seam").root,
            PayloadRoot::ZoteroParentItem
        );
        assert_eq!(target().payload_part().expect("seam").root, PayloadRoot::ZoteroAttachment);
    }

    #[test]
    fn same_leaf_collection_name_disambiguates_by_path() {
        let fields = ParentPayloadFields {
            key: Some("PARENT01".to_string()),
            collections: vec![
                CollectionMembership::new("Papers".to_string(), "Alpha / Papers".to_string()),
                CollectionMembership::new("Papers".to_string(), "Beta / Papers".to_string()),
            ],
            ..ParentPayloadFields::default()
        };
        let part = parent_item_part(&parent(fields)).expect("part");
        let collections = part.value.get("collections").and_then(|v| v.as_array()).expect("collections");
        assert_eq!(collections.len(), 2);
        assert_ne!(collections[0].get("path"), collections[1].get("path"));
    }
}
