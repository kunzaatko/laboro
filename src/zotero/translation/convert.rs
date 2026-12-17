//! Translated items (the server's Zotero API JSON) to library item data (`design.md` D3).
//!
//! The server's `key` and `version` are dropped, fields the item type does not have are dropped
//! with a warning, creators whose type the item type lacks become its primary creator type, and
//! child notes are kept apart: they are reported, never created.

use serde_json::{Map, Value};

use crate::zotero::item_schema::{ItemTypeCatalog, ItemTypeFields};

/// Structural keys of item data that are not schema fields but are kept.
const STRUCTURAL: [&str; 3] = ["itemType", "creators", "tags"];
/// Keys of the server's own making, or that would link to its objects.
const DROPPED: [&str; 6] = ["key", "version", "parentItem", "collections", "relations", "notes"];

/// One identifier's translation, ready to create or merge.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Translation {
    /// The first regular item as library item data.
    pub(crate) item: Map<String, Value>,
    /// Child notes the server attached (for example the arXiv comment), as `{itemType, note}`.
    pub(crate) notes: Vec<Value>,
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum ConvertError {
    #[error("the translation server returned no regular item")]
    NoItem,
    #[error("the translation server returned an item of unknown type `{0}`")]
    UnknownItemType(String),
}

/// Converts the server's response array.
pub(crate) fn convert(items: &[Value], catalog: &ItemTypeCatalog) -> Result<Translation, ConvertError> {
    let item_type = |item: &Value| item.get("itemType").and_then(Value::as_str).unwrap_or_default().to_owned();
    let (notes, regular): (Vec<&Value>, Vec<&Value>) = items.iter().partition(|item| item_type(item) == "note");
    let first = regular.first().ok_or(ConvertError::NoItem)?;
    let name = item_type(first);
    let fields = catalog.item_type(&name).ok_or(ConvertError::UnknownItemType(name))?;
    let mut warnings = Vec::new();
    if regular.len() > 1 {
        warnings.push(format!("the translation server returned {} items; the first is used", regular.len()));
    }
    let item = library_item(first, fields, &mut warnings);
    let notes = notes
        .into_iter()
        .filter_map(|note| note.get("note").and_then(Value::as_str))
        .map(|note| serde_json::json!({"itemType": "note", "note": note}))
        .collect();
    Ok(Translation {
        item,
        notes,
        warnings,
    })
}

fn library_item(raw: &Value, fields: ItemTypeFields<'_>, warnings: &mut Vec<String>) -> Map<String, Value> {
    let mut item = Map::new();
    let mut dropped = Vec::new();
    for (key, value) in raw.as_object().into_iter().flatten() {
        if DROPPED.contains(&key.as_str()) || value.as_str().is_some_and(|text| text.trim().is_empty()) {
            continue;
        }
        match key.as_str() {
            "creators" => {
                item.insert(key.clone(), Value::Array(creators(value, fields, warnings)));
            }
            "tags" => {
                item.insert(key.clone(), tags(value));
            }
            _ if STRUCTURAL.contains(&key.as_str()) || fields.has_field(key) => {
                item.insert(key.clone(), value.clone());
            }
            _ => dropped.push(key.as_str()),
        }
    }
    if !dropped.is_empty() {
        warnings.push(format!("dropped fields that `{}` does not have: {}", fields.name(), dropped.join(", ")));
    }
    item
}

/// Creators with only the four creator keys; a creator type the item type lacks becomes its
/// primary type (as Zotero does when an item's type changes).
pub(crate) fn creators(value: &Value, fields: ItemTypeFields<'_>, warnings: &mut Vec<String>) -> Vec<Value> {
    let mut remapped = Vec::new();
    let creators = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .map(|creator| {
            let mut kept: Map<String, Value> = ["creatorType", "firstName", "lastName", "name"]
                .into_iter()
                .filter_map(|key| creator.get(key).map(|value| (key.to_owned(), value.clone())))
                .collect();
            let creator_type = kept.get("creatorType").and_then(Value::as_str).unwrap_or_default().to_owned();
            if !fields.has_creator_type(&creator_type)
                && let Some(primary) = fields.primary_creator_type()
            {
                remapped.push(creator_type);
                kept.insert("creatorType".to_owned(), Value::String(primary.to_owned()));
            }
            Value::Object(kept)
        })
        .collect();
    if !remapped.is_empty() {
        remapped.sort();
        remapped.dedup();
        warnings.push(format!(
            "creator types that `{}` does not have became `{}`: {}",
            fields.name(),
            fields.primary_creator_type().unwrap_or_default(),
            remapped.join(", ")
        ));
    }
    creators
}

/// Tags as `{tag, type}`; the translators' subject tags are automatic (`type: 1`).
fn tags(value: &Value) -> Value {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tag| {
            let name = tag.get("tag").and_then(Value::as_str).filter(|name| !name.trim().is_empty())?;
            let mut kept = serde_json::json!({"tag": name});
            if let Some(kind) = tag.get("type").filter(|kind| kind.is_number()) {
                kept["type"] = kind.clone();
            }
            Some(kept)
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// A schema with the item types and fields the recorded translations use.
    pub(crate) const SCHEMA: &str = r#"{"itemTypes": [
      {"itemType": "journalArticle",
       "fields": [{"field": "title"}, {"field": "abstractNote"}, {"field": "publicationTitle"}, {"field": "volume"},
                  {"field": "issue"}, {"field": "pages"}, {"field": "date"}, {"field": "journalAbbreviation"},
                  {"field": "language"}, {"field": "DOI"}, {"field": "ISSN"}, {"field": "shortTitle"},
                  {"field": "url"}, {"field": "accessDate"}, {"field": "libraryCatalog"}, {"field": "extra"}],
       "creatorTypes": [{"creatorType": "author", "primary": true}, {"creatorType": "editor"}]},
      {"itemType": "preprint",
       "fields": [{"field": "title"}, {"field": "abstractNote"}, {"field": "repository", "baseField": "publisher"},
                  {"field": "archiveID", "baseField": "number"}, {"field": "date"}, {"field": "DOI"},
                  {"field": "url"}, {"field": "accessDate"}, {"field": "libraryCatalog"}, {"field": "extra"}],
       "creatorTypes": [{"creatorType": "author", "primary": true}]},
      {"itemType": "book",
       "fields": [{"field": "title"}, {"field": "edition"}, {"field": "place"}, {"field": "publisher"},
                  {"field": "date"}, {"field": "numPages"}, {"field": "ISBN"}, {"field": "callNumber"},
                  {"field": "libraryCatalog"}, {"field": "extra"}],
       "creatorTypes": [{"creatorType": "author", "primary": true}, {"creatorType": "editor"}]},
      {"itemType": "conferencePaper",
       "fields": [{"field": "title"}, {"field": "proceedingsTitle", "baseField": "publicationTitle"},
                  {"field": "conferenceName"}, {"field": "place"}, {"field": "publisher"}, {"field": "date"},
                  {"field": "pages"}, {"field": "DOI"}, {"field": "ISBN"}, {"field": "url"},
                  {"field": "accessDate"}, {"field": "libraryCatalog"}],
       "creatorTypes": [{"creatorType": "author", "primary": true}]},
      {"itemType": "note", "fields": [], "creatorTypes": []}
    ]}"#;

    fn pretty(value: &Value) -> String {
        serde_json::to_string_pretty(value).expect("serialises")
    }

    pub(crate) fn catalog() -> ItemTypeCatalog {
        ItemTypeCatalog::parse(SCHEMA.as_bytes()).expect("test schema parses")
    }

    pub(crate) fn fixture(name: &str) -> Vec<Value> {
        let text = match name {
            "doi" => include_str!("fixtures/doi-10.2307-4486062.json"),
            "conference" => include_str!("fixtures/doi-10.1109-cvpr.2016.90.json"),
            "isbn" => include_str!("fixtures/isbn-9780262033848.json"),
            "arxiv" => include_str!("fixtures/arxiv-1706.03762.json"),
            "pmid" => include_str!("fixtures/pmid-30044970.json"),
            other => panic!("no fixture {other}"),
        };
        serde_json::from_str(text).expect("fixture parses")
    }

    #[test]
    fn recorded_translations_become_library_items() {
        let catalog = catalog();
        for name in ["doi", "conference", "isbn", "arxiv", "pmid"] {
            let translation = convert(&fixture(name), &catalog).expect(name);
            let converted = json!({
                "item": translation.item,
                "notes": translation.notes,
                "warnings": translation.warnings,
            });
            insta::assert_snapshot!(format!("translation-{name}"), pretty(&converted));
            assert!(!translation.item.contains_key("key") && !translation.item.contains_key("version"));
        }
    }

    #[test]
    fn the_arxiv_comment_is_a_separate_note() {
        let translation = convert(&fixture("arxiv"), &catalog()).expect("arxiv");
        assert_eq!(translation.item["itemType"], "preprint");
        assert_eq!(translation.notes, vec![json!({"itemType": "note", "note": "Comment: 15 pages, 5 figures"})]);
    }

    #[test]
    fn foreign_fields_and_creator_types_are_reported() {
        let raw = vec![json!({
            "key": "X", "version": 0, "itemType": "preprint", "title": "T", "publicationTitle": "J", "empty": "",
            "creators": [{"creatorType": "editor", "lastName": "E", "extra": 1}, {"creatorType": "author", "name": "A"}],
            "tags": [{"tag": "auto", "type": 1}, {"tag": ""}, {"tag": "manual"}],
        })];
        let translation = convert(&raw, &catalog()).expect("converts");
        assert_eq!(
            Value::Object(translation.item),
            json!({"itemType": "preprint", "title": "T",
                   "creators": [{"creatorType": "author", "lastName": "E"}, {"creatorType": "author", "name": "A"}],
                   "tags": [{"tag": "auto", "type": 1}, {"tag": "manual"}]})
        );
        assert_eq!(
            translation.warnings,
            [
                "creator types that `preprint` does not have became `author`: editor",
                "dropped fields that `preprint` does not have: publicationTitle"
            ]
        );
    }

    #[test]
    fn unusable_responses_are_errors() {
        let catalog = catalog();
        assert_eq!(convert(&[], &catalog), Err(ConvertError::NoItem));
        assert_eq!(convert(&[json!({"itemType": "note", "note": "n"})], &catalog), Err(ConvertError::NoItem));
        assert_eq!(
            convert(&[json!({"itemType": "hologram"})], &catalog),
            Err(ConvertError::UnknownItemType("hologram".to_owned()))
        );
        let two = vec![json!({"itemType": "book", "title": "A"}), json!({"itemType": "book", "title": "B"})];
        let translation = convert(&two, &catalog).expect("first of two");
        assert_eq!(translation.item["title"], "A");
        assert_eq!(translation.warnings, ["the translation server returned 2 items; the first is used"]);
    }
}
