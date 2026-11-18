//! Zotero-owned payload parts for the multiform Qdrant payload.
//!
//! Materializes the `zotero.parent_item` and `zotero.attachment` roots from
//! the curated source contracts ([`ResolvedParentItem`]'s
//! [`crate::zotero::indexing_source::ParentPayloadFields`] and
//! [`ResolvedAttachmentTarget`]). Field casing,
//! types, cardinalities, and the omission policy follow the versioned V1
//! `zotero-indexing-source-contract` payload table exactly: Zotero source
//! casing is preserved; absent/null values, empty strings, empty arrays, and
//! empty objects are omitted while explicit `false` and numeric zero are
//! preserved. Operational freshness values (md5, mtime, byte length, source
//! kind, Zotero-Server-ID) are ledger/source values and never appear here.
//! The ordinary Zotero `version` field remains part of each approved payload.
//!
//! Both parts live under `semantic` (not the Zotero capability) because the
//! Qdrant payload is a semantic-capability contract; the Zotero capability
//! supplies the curated values through its concrete contracts.

#![allow(dead_code, reason = "Phase-4 payload parts consumed by pipeline orchestration phases")]

use std::num::NonZeroU32;

use qdrant_client::qdrant::FieldType;

use crate::semantic::payload::{PayloadError, PayloadIndexDeclaration, PayloadPart, PayloadPartProvider, PayloadRoot};
use crate::zotero::indexing_source::{
    AttachmentPayloadFields, ResolvedAttachmentMetadata, ResolvedAttachmentTarget, ResolvedParentItem,
};

/// The V1 Zotero payload version (both roots). A bump marks affected point
/// payloads stale for deterministic replacement.
pub(crate) const ZOTERO_PAYLOAD_VERSION: NonZeroU32 = NonZeroU32::MIN;

/// Materialize the `zotero.parent_item` payload part from a resolved parent.
pub(crate) fn parent_item_part(parent: &ResolvedParentItem) -> Result<PayloadPart, PayloadError> {
    PayloadPart::new(
        PayloadRoot::ZoteroParentItem,
        ZOTERO_PAYLOAD_VERSION,
        parent.payload.to_payload(),
        parent_index_declarations(),
    )
}

/// Materialize the `zotero.attachment` payload part from a resolved
/// attachment target.
///
pub(crate) fn attachment_part(target: &ResolvedAttachmentTarget) -> Result<PayloadPart, PayloadError> {
    attachment_fields_part(&target.payload)
}

fn attachment_fields_part(fields: &AttachmentPayloadFields) -> Result<PayloadPart, PayloadError> {
    PayloadPart::new(
        PayloadRoot::ZoteroAttachment,
        ZOTERO_PAYLOAD_VERSION,
        fields.to_payload(),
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

impl PayloadPartProvider for ResolvedAttachmentMetadata {
    fn payload_part(&self) -> Result<PayloadPart, PayloadError> {
        attachment_fields_part(&self.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::indexing_source::{
        AttachmentFreshnessIdentity, AttachmentMediaType, AttachmentPayloadFields, AttachmentSource,
        CollectionMembership, CuratedCreator, CuratedLink, CuratedTag, LibraryIdentity, LibraryType, ObjectVersion,
        ObservationSource, ParentPayloadFields, ZoteroObservationIdentity,
    };
    use serde_json::json;

    fn join_json_objects(parts: impl IntoIterator<Item = serde_json::Value>) -> serde_json::Value {
        let mut object = serde_json::Map::new();
        for part in parts {
            if let serde_json::Value::Object(fields) = part {
                object.extend(fields);
            }
        }
        serde_json::Value::Object(object)
    }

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
        let payload = AttachmentPayloadFields {
            key: Some("ATTACH01".into()),
            item_type: Some("attachment".into()),
            parent_item: Some("PARENT01".into()),
            link_mode: Some("imported_file".into()),
            title: Some("Attachment title".into()),
            content_type: Some("application/pdf".into()),
            filename: Some("Report.pdf".into()),
            charset: Some("UTF-8".into()),
            version: Some(3),
            date_added: Some("2026-03-04T05:06:07Z".into()),
            date_modified: Some("2026-03-05T05:06:07Z".into()),
            tags: vec![CuratedTag {
                tag: "scanned".into(),
                tag_type: Some(0),
            }],
            relations: vec![("related".into(), vec!["ITEM0002".into(), "ITEM0001".into()])],
            links_self: Some(CuratedLink {
                href: "https://api.zotero.org/items/ATTACH01".into(),
                link_type: Some("application/json".into()),
            }),
            links_alternate: Some(CuratedLink {
                href: "https://example.test/attachment".into(),
                link_type: Some("text/html".into()),
            }),
        };
        ResolvedAttachmentTarget::new_with_payload(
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
            payload,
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
            short_title: Some("Short".into()),
            publication_title: Some("Journal".into()),
            book_title: Some("Book".into()),
            conference_name: Some("Conference".into()),
            proceedings_title: Some("Proceedings".into()),
            university: Some("University".into()),
            publisher: Some("Publisher".into()),
            place: Some("Place".into()),
            date: Some("2024".into()),
            language: Some("en".into()),
            volume: Some("3".into()),
            issue: Some("2".into()),
            pages: Some("10-20".into()),
            edition: Some("2nd".into()),
            series: Some("Series".into()),
            series_title: Some("Series title".into()),
            version: Some(12),
            doi: Some("10.1000/xyz".to_string()),
            isbn: Some("9780000000000".into()),
            issn: Some("0000-0000".into()),
            url: Some("https://example.test/paper".into()),
            rights: Some("CC BY".into()),
            archive: Some("Archive".into()),
            archive_location: Some("Box 4".into()),
            call_number: Some("QA76.9".into()),
            library_catalog: Some("Library catalog".into()),
            extra: Some("Source extra".into()),
            date_added: Some("2026-03-04T05:06:07Z".into()),
            date_modified: Some("2026-03-05T05:06:07Z".into()),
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
            relations: vec![("related".into(), vec!["ITEM0002".into(), "ITEM0001".into()])],
            links_self: Some(CuratedLink {
                href: "https://api.zotero.org/items/PARENT01".into(),
                link_type: Some("application/json".into()),
            }),
            links_alternate: Some(CuratedLink {
                href: "https://example.test/paper".into(),
                link_type: Some("text/html".into()),
            }),
        };
        let part = parent_item_part(&parent(fields)).expect("part");
        assert_eq!(part.root, PayloadRoot::ZoteroParentItem);
        assert_eq!(part.version, NonZeroU32::MIN);
        let value = serde_json::Value::Object(part.value.clone());
        let expected = join_json_objects([
            json!({
                "key": "PARENT01",
                "itemType": "journalArticle",
                "title": "Deep Learning",
                "shortTitle": "Short",
                "publicationTitle": "Journal",
                "bookTitle": "Book",
                "conferenceName": "Conference",
                "proceedingsTitle": "Proceedings",
                "university": "University",
                "publisher": "Publisher",
                "place": "Place",
                "date": "2024",
                "language": "en",
                "volume": "3",
                "issue": "2",
                "pages": "10-20",
                "edition": "2nd",
                "series": "Series",
                "seriesTitle": "Series title"
            }),
            json!({
                "version": 12,
                "DOI": "10.1000/xyz",
                "ISBN": "9780000000000",
                "ISSN": "0000-0000",
                "url": "https://example.test/paper",
                "rights": "CC BY",
                "archive": "Archive",
                "archiveLocation": "Box 4",
                "callNumber": "QA76.9",
                "libraryCatalog": "Library catalog",
                "extra": "Source extra",
                "dateAdded": "2026-03-04T05:06:07Z",
                "dateModified": "2026-03-05T05:06:07Z"
            }),
            json!({
                "creators": [
                    { "creatorType": "author", "firstName": "Ada", "lastName": "Lovelace" },
                    { "creatorType": "author", "name": "Institutional Author" }
                ],
                "tags": [ { "tag": "ml", "type": 1 } ],
                "collections": [ { "name": "Papers", "path": "Research / Papers" } ]
            }),
            json!({
                "relations": {"related":["ITEM0001","ITEM0002"]},
                "links": {
                    "self":{"href":"https://api.zotero.org/items/PARENT01","type":"application/json"},
                    "alternate":{"href":"https://example.test/paper","type":"text/html"}
                }
            }),
        ]);
        assert_eq!(value, expected);
        // Zotero source casing is preserved exactly.
        assert!(!part.value.contains_key("abstractNote"));
        assert!(part.value.contains_key("itemType"));
    }

    #[test]
    fn parent_payload_keeps_zero_version_and_valid_tag_type() {
        // The curated schema has no boolean field; it does carry source
        // version and tag-type zero as valid values.
        let fields = ParentPayloadFields {
            version: Some(0),
            tags: vec![CuratedTag {
                tag: "kept".into(),
                tag_type: Some(0),
            }],
            ..Default::default()
        };
        assert_eq!(fields.to_payload(), json!({ "version": 0, "tags": [{"tag":"kept","type":0}] }));
    }

    #[test]
    fn generated_nested_record_rules_keep_valid_siblings_in_both_payload_roots() {
        let parent = ParentPayloadFields {
            creators: vec![
                CuratedCreator {
                    creator_type: String::new(),
                    first_name: None,
                    last_name: None,
                    name: Some("not enough without a role".into()),
                },
                CuratedCreator {
                    creator_type: "author".into(),
                    first_name: Some(String::new()),
                    last_name: None,
                    name: None,
                },
                CuratedCreator {
                    creator_type: "editor".into(),
                    first_name: None,
                    last_name: None,
                    name: Some("Name only".into()),
                },
                CuratedCreator {
                    creator_type: "author".into(),
                    first_name: Some("First".into()),
                    last_name: None,
                    name: None,
                },
                CuratedCreator {
                    creator_type: "author".into(),
                    first_name: None,
                    last_name: Some("Last".into()),
                    name: None,
                },
            ],
            tags: vec![
                CuratedTag {
                    tag: String::new(),
                    tag_type: Some(0),
                },
                CuratedTag {
                    tag: "kept".into(),
                    tag_type: Some(0),
                },
            ],
            collections: vec![
                CollectionMembership::new(String::new(), "Root / Leaf".into()),
                CollectionMembership::new("Leaf".into(), String::new()),
                CollectionMembership::new("Leaf".into(), "Root / Leaf".into()),
            ],
            links_self: Some(CuratedLink {
                href: String::new(),
                link_type: Some("application/json".into()),
            }),
            links_alternate: Some(CuratedLink {
                href: "https://example.test/parent".into(),
                link_type: None,
            }),
            ..Default::default()
        };
        assert_eq!(
            parent.to_payload(),
            json!({
                "creators":[
                    {"creatorType":"editor","name":"Name only"},
                    {"creatorType":"author","firstName":"First"},
                    {"creatorType":"author","lastName":"Last"}
                ],
                "tags":[{"tag":"kept","type":0}],
                "collections":[{"name":"Leaf","path":"Root / Leaf"}],
                "links":{"alternate":{"href":"https://example.test/parent"}}
            })
        );

        let attachment = AttachmentPayloadFields {
            tags: vec![
                CuratedTag {
                    tag: String::new(),
                    tag_type: Some(0),
                },
                CuratedTag {
                    tag: "kept".into(),
                    tag_type: Some(0),
                },
            ],
            links_self: Some(CuratedLink {
                href: String::new(),
                link_type: Some("application/json".into()),
            }),
            links_alternate: Some(CuratedLink {
                href: "https://example.test/attachment".into(),
                link_type: None,
            }),
            ..Default::default()
        };
        assert_eq!(
            attachment.to_payload(),
            json!({
                "tags":[{"tag":"kept","type":0}],
                "links":{"alternate":{"href":"https://example.test/attachment"}}
            })
        );

        let all_invalid = ParentPayloadFields {
            creators: vec![CuratedCreator {
                creator_type: String::new(),
                first_name: None,
                last_name: None,
                name: None,
            }],
            tags: vec![CuratedTag {
                tag: String::new(),
                tag_type: Some(0),
            }],
            collections: vec![CollectionMembership::new("Leaf".into(), String::new())],
            links_self: Some(CuratedLink {
                href: String::new(),
                link_type: None,
            }),
            ..Default::default()
        };
        assert_eq!(all_invalid.to_payload(), json!({}));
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
                "title": "Attachment title",
                "contentType": "application/pdf",
                "filename": "Report.pdf",
                "charset": "UTF-8",
                "version": 3,
                "dateAdded": "2026-03-04T05:06:07Z",
                "dateModified": "2026-03-05T05:06:07Z",
                "tags": [{"tag":"scanned","type":0}],
                "relations": {"related":["ITEM0001","ITEM0002"]},
                "links": {
                    "self":{"href":"https://api.zotero.org/items/ATTACH01","type":"application/json"},
                    "alternate":{"href":"https://example.test/attachment","type":"text/html"}
                },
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
