//! Compact MCP views of Zotero records: the collection tree and item summaries.
//!
//! Pure functions over the curated Zotero contracts; the handlers in [`super::tools`] fetch the
//! records and wrap the views into result envelopes.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::zotero::contracts::FulltextContent;
use crate::zotero::indexing_source::LibraryIdentity;
use crate::zotero::{Collection, Item};

/// One collection with its subcollections.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct CollectionNode {
    /// The collection key (use it in `collection_key` filters).
    pub key: String,
    pub name: String,
    /// The parent collection's key; absent for a top-level collection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Items directly in the collection, when Zotero reports it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<i64>,
    /// Subcollections, by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<CollectionNode>,
}

/// Why a subtree cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no collection has the key {0:?}")]
pub(crate) struct UnknownCollection(pub(crate) String);

/// The parent key of a collection; Zotero sends `false` for a top-level one.
fn parent_of(collection: &Collection) -> Option<String> {
    let parent = serde_json::to_value(&collection.data.parent_collection).ok()?;
    parent.as_str().filter(|key| !key.is_empty()).map(str::to_owned)
}

/// Builds the collection tree: top-level collections (and collections whose parent is not
/// listed) are roots, children are sorted by name, then key. With `parent`, only that
/// collection and its subcollections are returned.
pub(crate) fn collection_tree(
    collections: &[Collection],
    parent: Option<&str>,
) -> Result<Vec<CollectionNode>, UnknownCollection> {
    let keys: HashSet<&str> = collections.iter().map(|collection| collection.key.as_str()).collect();
    let mut children: HashMap<Option<String>, Vec<&Collection>> = HashMap::new();
    for collection in collections {
        let parent = parent_of(collection).filter(|key| keys.contains(key.as_str()));
        children.entry(parent).or_default().push(collection);
    }
    let by_key: BTreeMap<&str, &Collection> =
        collections.iter().map(|collection| (collection.key.as_str(), collection)).collect();
    let roots: Vec<&Collection> = match parent {
        Some(key) => vec![*by_key.get(key).ok_or_else(|| UnknownCollection(key.to_owned()))?],
        None => children.get(&None).cloned().unwrap_or_default(),
    };
    Ok(nodes(roots, &children, &mut HashSet::new()))
}

fn nodes(
    mut collections: Vec<&Collection>,
    children: &HashMap<Option<String>, Vec<&Collection>>,
    visited: &mut HashSet<String>,
) -> Vec<CollectionNode> {
    collections.sort_by(|a, b| a.data.name.cmp(&b.data.name).then_with(|| a.key.cmp(&b.key)));
    let mut out = Vec::with_capacity(collections.len());
    for collection in collections {
        // A parent cycle (never sent by Zotero) would otherwise recurse forever.
        if !visited.insert(collection.key.clone()) {
            continue;
        }
        let below = children.get(&Some(collection.key.clone())).cloned().unwrap_or_default();
        out.push(CollectionNode {
            key: collection.key.clone(),
            name: collection.data.name.clone(),
            parent: parent_of(collection),
            items: collection.meta.as_ref().and_then(|meta| meta.num_items),
            children: nodes(below, children, visited),
        });
    }
    out
}

/// What search results and `zotero_get_items` return for an item.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ItemSummary {
    /// The item key; pass it to `zotero_get_items` or, for a PDF, `zotero_read_document`.
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub citation_key: Option<String>,
    pub item_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Zotero's creator summary, such as `Doe and Roe` or `Doe et al.`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creators: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(rename = "DOI", skip_serializing_if = "Option::is_none")]
    pub doi: Option<String>,
    /// The collections holding the item; filters take their keys.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<CollectionRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The parent item of an attachment or note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_item: Option<String>,
    /// The item's PDF attachments.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pdfs: Vec<PdfAttachment>,
    /// `zotero://select/...`: opens the item in Zotero desktop on the user's machine.
    pub link: String,
    /// `include.fields`: the item's Zotero data (all of it, or the fields named), as Zotero sends it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<serde_json::Map<String, Value>>")]
    pub fields: Option<Value>,
}

/// What `zotero_get_items` returns for an item: its summary and the expansions asked for.
#[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ItemDetail {
    #[serde(flatten)]
    pub summary: ItemSummary,
    /// `include.notes`: the child notes, as Zotero sends them (`key`, `version`, `data.note` HTML…).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<serde_json::Map<String, Value>>>")]
    pub notes: Option<Vec<Item>>,
    /// `include.attachments`: every child attachment record, as Zotero sends it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<Vec<serde_json::Map<String, Value>>>")]
    pub attachments: Option<Vec<Item>>,
    /// `include.fulltext`: Zotero's full text (`content`, page or character counts).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<serde_json::Map<String, Value>>")]
    pub fulltext: Option<FulltextContent>,
}

/// A collection holding an item.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct CollectionRef {
    pub key: String,
    /// Absent when the collection could not be listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A PDF attachment of an item.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct PdfAttachment {
    /// The attachment key; read it with `zotero_read_document`.
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Pages of the PDF, when an extraction is cached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    /// An extraction is cached: its outline, sections and pages can be read.
    pub extracted: bool,
    /// `laboro://attachments/{key}/sections` when extracted: the outline with section sizes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    /// The attachment's Zotero `md5`, which locates its cached extraction.
    #[serde(skip)]
    pub(crate) md5: Option<String>,
}

fn text(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// The summary of `item` without PDF attachments or expansions.
pub(crate) fn summarize(item: &Item, library: LibraryIdentity) -> ItemSummary {
    let json = serde_json::to_value(item).unwrap_or_default();
    let year = text(&json, "/meta/parsedDate").and_then(|date| {
        date.get(..4).filter(|year| year.bytes().all(|byte| byte.is_ascii_digit())).map(str::to_owned)
    });
    let strings = |pointer: &str, field: Option<&str>| -> Vec<String> {
        json.pointer(pointer)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| match field {
                Some(field) => entry.get(field).and_then(Value::as_str),
                None => entry.as_str(),
            })
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect()
    };
    ItemSummary {
        key: item.key.clone(),
        citation_key: text(&json, "/data/citationKey"),
        item_type: item.data.item_type.clone(),
        title: text(&json, "/data/title"),
        creators: text(&json, "/meta/creatorSummary"),
        year,
        doi: text(&json, "/data/DOI"),
        collections: strings("/data/collections", None)
            .into_iter()
            .map(|key| CollectionRef {
                key,
                name: None,
            })
            .collect(),
        tags: strings("/data/tags", Some("tag")),
        parent_item: text(&json, "/data/parentItem"),
        pdfs: Vec::new(),
        link: crate::semantic::links::item_link(library, &item.key),
        fields: None,
    }
}

/// Whether the item has child items, so its attachments are worth listing.
pub(crate) fn has_children(item: &Item) -> bool {
    item.meta.as_ref().and_then(|meta| meta.num_children).is_some_and(|children| children > 0)
}

/// The PDF attachments among `children` (by content type), in Zotero's order.
pub(crate) fn pdf_attachments<'a>(children: impl IntoIterator<Item = &'a Item>) -> Vec<PdfAttachment> {
    children
        .into_iter()
        .filter(|child| child.data.item_type == "attachment")
        .filter_map(|child| {
            let json = serde_json::to_value(&child.data).ok()?;
            (text(&json, "/contentType").as_deref() == Some("application/pdf")).then(|| PdfAttachment {
                key: child.key.clone(),
                title: text(&json, "/title"),
                pages: None,
                extracted: false,
                outline: None,
                md5: text(&json, "/md5").map(|md5| md5.to_ascii_lowercase()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::generated::zotero_web::types;

    fn collection(key: &str, name: &str, parent: Option<&str>, items: i64) -> Collection {
        Collection::from(types::Collection {
            data: types::CollectionData {
                key: Some(key.into()),
                name: name.into(),
                parent_collection: Some(match parent {
                    Some(parent) => types::CollectionDataParentCollection::String(parent.into()),
                    None => types::CollectionDataParentCollection::Boolean(false),
                }),
                ..Default::default()
            },
            key: key.into(),
            meta: Some(types::Meta {
                num_items: Some(items),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    fn library() -> Vec<Collection> {
        vec![
            collection("CHILDB01", "Beta", Some("ROOT0001"), 2),
            collection("ROOT0002", "Archive", None, 0),
            collection("CHILDA01", "Alpha", Some("ROOT0001"), 5),
            collection("GRAND001", "Deep", Some("CHILDA01"), 1),
            collection("ROOT0001", "Projects", None, 3),
            collection("ORPHAN01", "Orphan", Some("MISSING1"), 4),
        ]
    }

    fn shape(nodes: &[CollectionNode]) -> Vec<String> {
        nodes.iter().map(|node| format!("{}{:?}", node.key, shape(&node.children))).collect()
    }

    #[test]
    fn the_tree_nests_children_by_name_and_keeps_orphans() {
        let tree = collection_tree(&library(), None).expect("tree");
        assert_eq!(
            shape(&tree),
            ["ROOT0002[]", "ORPHAN01[]", "ROOT0001[\"CHILDA01[\\\"GRAND001[]\\\"]\", \"CHILDB01[]\"]",]
        );
        let projects = &tree[2];
        assert_eq!((projects.items, projects.parent.as_deref()), (Some(3), None));
        assert_eq!(projects.children[0].parent.as_deref(), Some("ROOT0001"));
        assert_eq!(tree[1].parent.as_deref(), Some("MISSING1"), "an orphan keeps its parent key");
    }

    #[test]
    fn summaries_carry_the_citing_fields_and_pdfs_by_content_type() {
        let item: Item = serde_json::from_value::<types::Item>(serde_json::json!({
            "key": "ITEM0001", "version": 3,
            "meta": {"creatorSummary": "Doe and Roe", "parsedDate": "2021-03-04", "numChildren": 2},
            "data": {"key": "ITEM0001", "itemType": "journalArticle", "title": "Optics", "DOI": "10.1/x",
                "citationKey": "doe2021optics", "collections": ["COLL0001"], "tags": [{"tag": "ml"}, {"tag": ""}],
                "creators": [], "relations": {}}
        }))
        .expect("item")
        .into();
        let library = LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 7);
        let summary = summarize(&item, library);
        assert_eq!(
            (summary.citation_key.as_deref(), summary.creators.as_deref(), summary.year.as_deref()),
            (Some("doe2021optics"), Some("Doe and Roe"), Some("2021"))
        );
        assert_eq!((summary.doi.as_deref(), summary.tags.as_slice()), (Some("10.1/x"), &["ml".to_owned()][..]));
        assert_eq!(
            summary.collections.iter().map(|collection| collection.key.as_str()).collect::<Vec<_>>(),
            ["COLL0001"]
        );
        assert_eq!(summary.link, "zotero://select/library/items/ITEM0001");
        assert!(has_children(&item));

        let child = |key: &str, content_type: &str| -> Item {
            serde_json::from_value::<types::Item>(serde_json::json!({
                "key": key, "version": 1,
                "data": {"key": key, "itemType": "attachment", "contentType": content_type, "title": "Full Text",
                    "md5": "ABC", "parentItem": "ITEM0001", "creators": [], "tags": [], "collections": []}
            }))
            .expect("child")
            .into()
        };
        let pdfs = pdf_attachments(&[child("PDF00001", "application/pdf"), child("HTML0001", "text/html")]);
        assert_eq!(pdfs.iter().map(|pdf| pdf.key.as_str()).collect::<Vec<_>>(), ["PDF00001"]);
        assert_eq!(pdfs[0].md5.as_deref(), Some("abc"));
    }

    #[test]
    fn a_parent_selects_its_subtree() {
        let subtree = collection_tree(&library(), Some("CHILDA01")).expect("subtree");
        assert_eq!(shape(&subtree), ["CHILDA01[\"GRAND001[]\"]"]);
        assert_eq!(collection_tree(&library(), Some("NOPE0001")), Err(UnknownCollection("NOPE0001".into())));
    }
}
