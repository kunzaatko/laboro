//! Item-type documentation from the Zotero schema JSON (`GET /schema`).
//!
//! Only what the documentation needs is parsed: item types with their ordered fields (and base
//! field), creator types, and the `en-US` labels. Unknown fields are ignored. The raw schema is
//! fetched by the driver; this module is pure parsing and Markdown rendering.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Deserialize;

const LABEL_LOCALE: &str = "en-US";

#[derive(Deserialize)]
struct RawSchema {
    #[serde(rename = "itemTypes", default)]
    item_types: Vec<RawItemType>,
    #[serde(default)]
    locales: HashMap<String, RawLocale>,
}

#[derive(Deserialize)]
struct RawItemType {
    #[serde(rename = "itemType")]
    item_type: String,
    #[serde(default)]
    fields: Vec<RawField>,
    #[serde(rename = "creatorTypes", default)]
    creator_types: Vec<RawCreatorType>,
}

#[derive(Deserialize)]
struct RawField {
    field: String,
    #[serde(rename = "baseField", default)]
    base_field: Option<String>,
}

#[derive(Deserialize)]
struct RawCreatorType {
    #[serde(rename = "creatorType")]
    creator_type: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize, Default)]
struct RawLocale {
    #[serde(rename = "itemTypes", default)]
    item_types: HashMap<String, String>,
    #[serde(default)]
    fields: HashMap<String, String>,
    #[serde(rename = "creatorTypes", default)]
    creator_types: HashMap<String, String>,
}

/// The parsed schema, ready to render.
pub(crate) struct ItemTypeCatalog {
    raw: Vec<RawItemType>,
    labels: RawLocale,
}

impl ItemTypeCatalog {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let mut schema: RawSchema = serde_json::from_slice(bytes)?;
        Ok(Self {
            raw: schema.item_types,
            labels: schema.locales.remove(LABEL_LOCALE).unwrap_or_default(),
        })
    }

    fn label<'a>(labels: &'a HashMap<String, String>, name: &'a str) -> &'a str {
        labels.get(name).map_or(name, String::as_str)
    }

    /// `zotero://docs/zotero/item-types`: every item type with its label.
    pub(crate) fn list_markdown(&self) -> String {
        let mut out = String::from(
            "# Zotero item types\n\nUse the internal name (first column) as `itemType`, e.g. in \
             `item_types` filters. Fields and creator types of one type: \
             `zotero://docs/zotero/item-types/{item_type}/fields`.\n\n| Item type | Label |\n|---|---|\n",
        );
        for item_type in &self.raw {
            let label = Self::label(&self.labels.item_types, &item_type.item_type);
            let _ = writeln!(out, "| `{}` | {label} |", item_type.item_type);
        }
        out
    }

    /// `zotero://docs/zotero/item-types/{item_type}/fields`; `None` for an unknown type.
    pub(crate) fn fields_markdown(&self, name: &str) -> Option<String> {
        let item_type = self.raw.iter().find(|item_type| item_type.item_type == name)?;
        let label = Self::label(&self.labels.item_types, name);
        let mut out = format!(
            "# Fields of `{name}` ({label})\n\nIn Zotero's order.\n\n| Field | Label | Base field |\n|---|---|---|\n"
        );
        for field in &item_type.fields {
            let base = field.base_field.as_deref().map_or_else(String::new, |base| format!("`{base}`"));
            let _ =
                writeln!(out, "| `{}` | {} | {base} |", field.field, Self::label(&self.labels.fields, &field.field));
        }
        out.push_str(
            "\nA base field is the generic field a type-specific field maps to (for example `publicationTitle`).\n\n\
             ## Creator types\n\n",
        );
        for creator in &item_type.creator_types {
            let primary = if creator.primary {
                " (primary)"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "- `{}`: {}{primary}",
                creator.creator_type,
                Self::label(&self.labels.creator_types, &creator.creator_type)
            );
        }
        Some(out)
    }
}

#[cfg(test)]
pub(crate) const FIXTURE_SCHEMA: &str = r#"{
  "version": 42,
  "itemTypes": [
    {"itemType": "journalArticle", "unknownKey": true,
     "fields": [{"field": "title"}, {"field": "publicationTitle"}, {"field": "date"}],
     "creatorTypes": [{"creatorType": "author", "primary": true}, {"creatorType": "editor"}]},
    {"itemType": "conferencePaper",
     "fields": [{"field": "title"}, {"field": "proceedingsTitle", "baseField": "publicationTitle"}],
     "creatorTypes": [{"creatorType": "author", "primary": true}]}
  ],
  "locales": {
    "en-US": {"itemTypes": {"journalArticle": "Journal Article", "conferencePaper": "Conference Paper"},
              "fields": {"title": "Title", "publicationTitle": "Publication", "proceedingsTitle": "Proceedings Title"},
              "creatorTypes": {"author": "Author", "editor": "Editor"}},
    "de-DE": {"itemTypes": {"journalArticle": "Zeitschriftenartikel"}}
  },
  "meta": {}
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_types_with_labels() {
        let catalog = ItemTypeCatalog::parse(FIXTURE_SCHEMA.as_bytes()).expect("parses");
        let list = catalog.list_markdown();
        assert!(list.contains("| `journalArticle` | Journal Article |"));
        assert!(list.contains("| `conferencePaper` | Conference Paper |"));
    }

    #[test]
    fn fields_keep_schema_order_and_show_base_fields_and_creators() {
        let catalog = ItemTypeCatalog::parse(FIXTURE_SCHEMA.as_bytes()).expect("parses");
        insta::assert_snapshot!(
            "item-type-fields-conference-paper",
            catalog.fields_markdown("conferencePaper").expect("known")
        );
        let article = catalog.fields_markdown("journalArticle").expect("known");
        let positions: Vec<_> =
            ["`title`", "`publicationTitle`", "`date`"].iter().map(|f| article.find(f).expect(f)).collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "schema order");
        assert!(article.contains("- `author`: Author (primary)"));
        assert!(article.contains("- `editor`: Editor\n"));
        assert!(catalog.fields_markdown("nope").is_none());
    }

    #[test]
    fn missing_labels_fall_back_to_names() {
        let catalog = ItemTypeCatalog::parse(br#"{"itemTypes":[{"itemType":"book","fields":[{"field":"title"}]}]}"#)
            .expect("parses");
        assert!(catalog.list_markdown().contains("| `book` | book |"));
        assert!(catalog.fields_markdown("book").expect("known").contains("| `title` | title |  |"));
    }
}
