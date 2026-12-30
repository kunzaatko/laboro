//! Zotero parent and attachment payload projection.
//!
//! Plain functions over the item `data` JSON. Native Zotero field names are
//! copied through one constant allowlist; unknown fields are never copied.
//! Empty strings, arrays, objects and nulls are omitted.

use serde_json::{Map, Value};

/// Native Zotero field names copied verbatim into `zotero.parent_item`.
pub(crate) const PARENT_FIELDS: &[&str] = &[
    "key",
    "version",
    "itemType",
    "title",
    "shortTitle",
    "abstractNote",
    "date",
    "publicationTitle",
    "bookTitle",
    "conferenceName",
    "proceedingsTitle",
    "university",
    "repository",
    "archiveID",
    "publisher",
    "place",
    "language",
    "volume",
    "issue",
    "pages",
    "edition",
    "series",
    "seriesTitle",
    "DOI",
    "citationKey",
    "ISBN",
    "ISSN",
    "url",
    "rights",
    "archive",
    "archiveLocation",
    "callNumber",
    "libraryCatalog",
    "extra",
    "dateAdded",
    "dateModified",
];

/// Attachment payload members as `(payload name, Zotero data field)`.
pub(crate) const ATTACHMENT_FIELDS: &[(&str, &str)] = &[
    ("key", "key"),
    ("title", "title"),
    ("filename", "filename"),
    ("content_type", "contentType"),
    ("md5", "md5"),
    ("mtime", "mtime"),
    ("version", "version"),
    ("parent_item", "parentItem"),
];

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn insert_nonempty(payload: &mut Map<String, Value>, name: &str, value: Value) {
    if !is_empty(&value) {
        payload.insert(name.to_owned(), value);
    }
}

/// First standalone four-digit run in `date`, e.g. `"March 2019"` or `"2019-03-04"`.
fn year_from_date(date: &str) -> Option<u32> {
    date.split(|c: char| !c.is_ascii_digit()).find(|run| run.len() == 4).and_then(|run| run.parse().ok())
}

fn creator_display(creator: &Value) -> Option<String> {
    let part = |field: &str| creator.get(field).and_then(Value::as_str).filter(|text| !text.is_empty());
    if let Some(name) = part("name") {
        return Some(name.to_owned());
    }
    match (part("lastName"), part("firstName")) {
        (Some(last), Some(first)) => Some(format!("{last}, {first}")),
        (Some(single), None) | (None, Some(single)) => Some(single.to_owned()),
        (None, None) => None,
    }
}

fn strings(items: Option<&Value>, extract: impl Fn(&Value) -> Option<String>) -> Value {
    Value::Array(items.and_then(Value::as_array).into_iter().flatten().filter_map(extract).map(Value::String).collect())
}

/// Builds the `zotero.parent_item` payload root from a parent item's `data`.
pub(crate) fn parent_item_payload(data: &Value) -> Value {
    let mut payload = Map::new();
    for field in PARENT_FIELDS {
        if let Some(value) = data.get(*field) {
            insert_nonempty(&mut payload, field, value.clone());
        }
    }
    if let Some(year) = data.get("date").and_then(Value::as_str).and_then(year_from_date) {
        payload.insert("year".into(), year.into());
    }
    insert_nonempty(&mut payload, "creators", strings(data.get("creators"), creator_display));
    insert_nonempty(
        &mut payload,
        "tags",
        strings(data.get("tags"), |tag| {
            tag.get("tag").and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned)
        }),
    );
    insert_nonempty(
        &mut payload,
        "collections",
        strings(data.get("collections"), |key| key.as_str().filter(|text| !text.is_empty()).map(str::to_owned)),
    );
    Value::Object(payload)
}

/// Builds the `zotero.attachment` payload root from an attachment item's `data`.
pub(crate) fn attachment_payload(data: &Value) -> Value {
    let mut payload = Map::new();
    for (name, field) in ATTACHMENT_FIELDS {
        if let Some(value) = data.get(*field) {
            insert_nonempty(&mut payload, name, value.clone());
        }
    }
    Value::Object(payload)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unknown_fields_are_not_copied() {
        let payload = parent_item_payload(&json!({"title": "T", "mysteryField": "x", "relations": {"a": "b"}}));
        assert_eq!(payload, json!({"title": "T"}));
    }

    #[test]
    fn year_is_parsed_from_date() {
        for (date, year) in
            [("March 2019", Some(2019)), ("2019-03-04", Some(2019)), ("4/3/2019", Some(2019)), ("n.d.", None)]
        {
            assert_eq!(
                parent_item_payload(&json!({"date": date})).get("year"),
                year.map(Value::from).as_ref(),
                "{date}"
            );
        }
        assert!(parent_item_payload(&json!({})).get("year").is_none());
    }

    #[test]
    fn creators_use_display_strings() {
        let payload = parent_item_payload(&json!({"creators": [
            {"creatorType": "author", "firstName": "Ada", "lastName": "Lovelace"},
            {"creatorType": "author", "lastName": "Plato"},
            {"creatorType": "author", "name": "OpenAI"},
            {"creatorType": "author"},
        ]}));
        assert_eq!(payload["creators"], json!(["Lovelace, Ada", "Plato", "OpenAI"]));
    }

    #[test]
    fn empty_values_are_omitted() {
        let payload = parent_item_payload(&json!({
            "title": "", "abstractNote": null, "creators": [], "tags": [{"tag": ""}], "collections": [], "DOI": "10.1/x"
        }));
        assert_eq!(payload, json!({"DOI": "10.1/x"}));
        assert_eq!(attachment_payload(&json!({"title": "", "filename": null, "md5": "abc"})), json!({"md5": "abc"}));
    }

    #[test]
    fn attachment_fields_are_renamed() {
        let payload = attachment_payload(&json!({
            "key": "ATTACH01", "title": "Full Text", "filename": "p.pdf", "contentType": "application/pdf",
            "md5": "d41d8cd9", "mtime": 1700000000000_i64, "version": 9, "parentItem": "PARENT01",
            "linkMode": "imported_file", "note": "ignored"
        }));
        assert_eq!(
            payload,
            json!({
                "key": "ATTACH01", "title": "Full Text", "filename": "p.pdf", "content_type": "application/pdf",
                "md5": "d41d8cd9", "mtime": 1700000000000_i64, "version": 9, "parent_item": "PARENT01"
            })
        );
    }

    #[test]
    fn journal_article_snapshot() {
        let data = json!({
            "key": "ABCD2345", "version": 412, "itemType": "journalArticle",
            "title": "Attention Is All You Need Revisited",
            "abstractNote": "We revisit the transformer architecture.",
            "date": "March 2019", "publicationTitle": "Journal of Machine Learning", "volume": "20",
            "issue": "3", "pages": "1-35", "DOI": "10.1000/jml.2019.3", "ISSN": "1532-4435",
            "url": "https://example.org/jml/2019/3", "language": "en", "extra": "",
            "creators": [
                {"creatorType": "author", "firstName": "Ada", "lastName": "Lovelace"},
                {"creatorType": "editor", "name": "The Editorial Board"}
            ],
            "tags": [{"tag": "transformers", "type": 1}, {"tag": "nlp"}],
            "collections": ["COLL0001", "COLL0002"],
            "relations": {"dc:relation": "http://zotero.org/users/1/items/XYZ"},
            "dateAdded": "2024-01-02T03:04:05Z", "dateModified": "2024-02-03T04:05:06Z",
            "unlistedField": "dropped"
        });
        insta::assert_snapshot!(
            "parent-journal-article",
            serde_json::to_string_pretty(&parent_item_payload(&data)).expect("serializes")
        );
    }
}
