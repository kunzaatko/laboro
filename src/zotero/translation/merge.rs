//! The enrichment merge (`design.md` D6): fill empty fields, report differing ones.
//!
//! A field is filled when the item's type has it, the item's value is empty and the translated
//! value is not. A translated field of another type fills the item's field with the same base
//! field (`proceedingsTitle` → `publicationTitle`), unless the translation has that field itself. A differing non-empty value is a conflict and is left alone; values that differ
//! only in case, whitespace or (for ISBN) hyphens and order are equal. The item's type never
//! changes, creators are filled only when the item has none, and bookkeeping, `extra`, tags,
//! notes, relations and collections are never written.

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

use super::convert;
use super::identifier::same_isbns;
use crate::zotero::item_schema::ItemTypeFields;

/// Keys the merge never writes.
const NEVER_WRITTEN: [&str; 14] = [
    "itemType",
    "key",
    "version",
    "dateAdded",
    "dateModified",
    "accessDate",
    "libraryCatalog",
    "extra",
    "tags",
    "notes",
    "relations",
    "collections",
    "parentItem",
    "deleted",
];

/// A field whose current value differs from the translation; it is left unchanged unless an
/// interactive review overwrites it.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub(crate) struct FieldConflict {
    /// The Zotero field name (`creators` for the creator list).
    pub(crate) field: String,
    /// The item's value, kept.
    pub(crate) current: Value,
    /// The translated value, not written.
    pub(crate) translated: Value,
    /// What an overwrite writes: the translated text, or the creators fitted to the item's type.
    #[serde(skip)]
    pub(crate) overwrite: Value,
}

/// What enriching one item would change.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MergePlan {
    /// Field name to the value it gets; the patch body.
    pub(crate) fills: Map<String, Value>,
    pub(crate) conflicts: Vec<FieldConflict>,
    pub(crate) warnings: Vec<String>,
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

/// Case- and whitespace-insensitive form.
fn folded(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn same_value(field: &str, current: &str, translated: &str) -> bool {
    if field == "ISBN"
        && let Some(same) = same_isbns(current, translated)
    {
        return same;
    }
    folded(current) == folded(translated)
}

/// A creator as `(type, last name or single name, first name)`, folded.
fn creator_key(creator: &Value) -> (String, String, String) {
    let part = |key: &str| folded(creator.get(key).and_then(Value::as_str).unwrap_or_default());
    let last = match part("lastName") {
        last if last.is_empty() => part("name"),
        last => last,
    };
    (part("creatorType"), last, part("firstName"))
}

/// Plans the enrichment of `current` (an item's `data` JSON) from `translated` (converted library
/// item data, possibly of another type); `fields` describes the item's own type and `source` the
/// translation's, when the schema knows it.
pub(crate) fn plan(
    current: &Value,
    translated: &Map<String, Value>,
    fields: ItemTypeFields<'_>,
    source: Option<ItemTypeFields<'_>>,
) -> MergePlan {
    let mut plan = MergePlan::default();
    let translated_type = translated.get("itemType").and_then(Value::as_str).unwrap_or_default();
    let mut foreign = Vec::new();
    for (field, value) in translated {
        if NEVER_WRITTEN.contains(&field.as_str()) || field == "creators" || is_empty(Some(value)) {
            continue;
        }
        let target = if fields.has_field(field) {
            Some(field.as_str())
        } else {
            source.and_then(|source| source.base_of(field)).and_then(|base| fields.field_for_base(base))
        };
        let Some(target) = target else {
            foreign.push(field.as_str());
            continue;
        };
        if target != field && !is_empty(translated.get(target)) {
            continue;
        }
        let Some(translated_text) = text(value) else {
            continue;
        };
        match current.get(target) {
            existing if is_empty(existing) => {
                plan.fills.insert(target.to_owned(), Value::String(translated_text));
            }
            Some(existing) => {
                let differs = text(existing).is_none_or(|current| !same_value(target, &current, &translated_text));
                if differs {
                    plan.conflicts.push(FieldConflict {
                        field: target.to_owned(),
                        current: existing.clone(),
                        translated: value.clone(),
                        overwrite: Value::String(translated_text),
                    });
                }
            }
            None => {}
        }
    }
    merge_creators(current, translated, fields, &mut plan);
    if translated_type != fields.name() {
        let mut warning = format!(
            "the translation is a `{translated_type}`; the item stays a `{}` and only its fields are filled",
            fields.name()
        );
        if !foreign.is_empty() {
            warning.push_str(&format!(" (not filled: {})", foreign.join(", ")));
        }
        plan.warnings.push(warning);
    }
    plan
}

fn merge_creators(current: &Value, translated: &Map<String, Value>, fields: ItemTypeFields<'_>, plan: &mut MergePlan) {
    let Some(theirs) = translated.get("creators").filter(|creators| !is_empty(Some(creators))) else {
        return;
    };
    let ours = current.get("creators");
    if is_empty(ours) {
        let creators = convert::creators(theirs, fields, &mut plan.warnings);
        plan.fills.insert("creators".to_owned(), Value::Array(creators));
        return;
    }
    let keys = |creators: Option<&Value>| -> Vec<_> {
        creators.and_then(Value::as_array).into_iter().flatten().map(creator_key).collect()
    };
    if keys(ours) != keys(Some(theirs)) {
        // The fitting's warnings belong to a fill; an overwrite shows both lists instead.
        let fitted = convert::creators(theirs, fields, &mut Vec::new());
        plan.conflicts.push(FieldConflict {
            field: "creators".to_owned(),
            current: ours.cloned().unwrap_or(Value::Null),
            translated: theirs.clone(),
            overwrite: Value::Array(fitted),
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::translation::convert::tests::{catalog, fixture};
    use crate::zotero::translation::convert::{Translation, convert};

    fn translation(name: &str) -> Translation {
        convert(&fixture(name), &catalog()).expect(name)
    }

    fn plan_for(current: Value, name: &str) -> MergePlan {
        let catalog = catalog();
        let item_type = current["itemType"].as_str().expect("itemType").to_owned();
        let translation = translation(name);
        let source = translation.item.get("itemType").and_then(Value::as_str).and_then(|name| catalog.item_type(name));
        plan(&current, &translation.item, catalog.item_type(&item_type).expect("known type"), source)
    }

    fn snapshot(plan: &MergePlan) -> String {
        let plan = json!({"fills": plan.fills, "conflicts": plan.conflicts, "warnings": plan.warnings});
        serde_json::to_string_pretty(&plan).expect("serialises")
    }

    #[test]
    fn missing_abstract_and_pages_are_filled_without_conflicts() {
        let plan = plan_for(
            json!({"itemType": "journalArticle", "key": "ABCD2345", "version": 7,
                   "title": "Can history be open source?  Wikipedia and the future of the past",
                   "DOI": "10.2307/4486062", "date": "2006-06-01", "pages": "",
                   "creators": [{"creatorType": "author", "firstName": "R.", "lastName": "Rosenzweig"}],
                   "extra": "", "tags": [{"tag": "mine"}]}),
            "doi",
        );
        assert!(plan.conflicts.is_empty(), "{:?}", plan.conflicts);
        assert_eq!(plan.fills["pages"], "117-146");
        insta::assert_snapshot!("merge-thin-journal-article", snapshot(&plan));
    }

    #[test]
    fn a_different_date_is_a_conflict_and_keeps_its_value() {
        let plan = plan_for(
            json!({"itemType": "preprint", "title": "Attention Is All You Need", "date": "2017",
                   "creators": [{"creatorType": "author", "firstName": "Ashish", "lastName": "Vaswani"}]}),
            "arxiv",
        );
        assert!(!plan.fills.contains_key("date"));
        let date = plan.conflicts.iter().find(|conflict| conflict.field == "date").expect("date conflict");
        assert_eq!((&date.current, &date.translated), (&json!("2017"), &json!("2023-08-02")));
        assert!(plan.conflicts.iter().any(|conflict| conflict.field == "creators"), "differing creator lists");
        assert!(!plan.fills.contains_key("creators"));
    }

    #[test]
    fn another_item_type_fills_only_the_items_own_fields() {
        let plan = plan_for(json!({"itemType": "journalArticle", "title": "Attention Is All You Need"}), "arxiv");
        assert!(!plan.fills.contains_key("itemType"));
        assert!(!plan.fills.contains_key("archiveID") && !plan.fills.contains_key("repository"));
        assert!(plan.fills.contains_key("abstractNote") && plan.fills.contains_key("creators"));
        insta::assert_snapshot!("merge-preprint-into-journal-article", snapshot(&plan));
    }

    #[test]
    fn fields_of_another_type_fill_the_items_field_with_the_same_base_field() {
        let plan = plan_for(json!({"itemType": "journalArticle", "title": "Deep Residual Learning"}), "conference");
        let proceedings = translation("conference").item["proceedingsTitle"].clone();
        assert_eq!(plan.fills.get("publicationTitle"), Some(&proceedings));
        assert!(!plan.fills.contains_key("proceedingsTitle"));
    }

    #[test]
    fn excluded_fields_are_never_written() {
        let plan = plan_for(json!({"itemType": "preprint", "title": "Attention Is All You Need"}), "arxiv");
        for field in ["extra", "accessDate", "libraryCatalog", "tags", "itemType"] {
            assert!(!plan.fills.contains_key(field), "{field}");
        }
        assert!(plan.fills.contains_key("archiveID"));
        assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    }

    #[test]
    fn equal_values_ignore_case_whitespace_and_isbn_formatting() {
        let plan = plan_for(
            json!({"itemType": "book", "title": "INTRODUCTION  TO Algorithms", "ISBN": "978-0-262-53305-8 0262033844",
                   "creators": [{"creatorType": "editor", "firstName": "thomas h.", "lastName": "CORMEN"}],
                   "publisher": "MIT Press", "date": "2009", "edition": "3rd ed", "place": "Cambridge, Mass",
                   "numPages": "1292", "callNumber": "QA76.6 .C662 2009"}),
            "isbn",
        );
        assert_eq!(plan, MergePlan::default());
    }

    #[test]
    fn an_item_without_creators_gets_them_with_valid_types() {
        let catalog = catalog();
        let translated = json!({"itemType": "book", "creators": [{"creatorType": "contributor", "lastName": "C"}]});
        let plan = plan(
            &json!({"itemType": "preprint", "creators": []}),
            translated.as_object().expect("object"),
            catalog.item_type("preprint").expect("known"),
            catalog.item_type("book"),
        );
        assert_eq!(plan.fills["creators"], json!([{"creatorType": "author", "lastName": "C"}]));
    }
}
