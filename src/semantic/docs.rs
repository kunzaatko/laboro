//! Markdown documentation of the Qdrant point schema and the search filters.
//!
//! Both documents are generated from the constants the code itself uses (the payload index list,
//! the parent and attachment field lists, the filter payload paths), so they cannot drift from
//! the implementation. Only the prose meaning of the chunk and index fields lives here.

use std::fmt::Write as _;

use crate::semantic::index::PAYLOAD_VERSION;
use crate::semantic::payload::{ATTACHMENT_FIELDS, PARENT_FIELDS};
use crate::semantic::qdrant::{DENSE_VECTOR, IndexKind, PAYLOAD_INDEXES};
use crate::semantic::search::{BIBLIOGRAPHY, COLLECTIONS, CREATORS, ITEM_KEY, ITEM_TYPE, TAGS, YEAR};

/// Derived `zotero.parent_item` members: `(name, type, meaning)`.
const PARENT_DERIVED: &[(&str, &str, &str)] = &[
    ("year", "integer", "First standalone four-digit run of `date` (`March 2019` gives 2019); absent when none."),
    ("creators", "string[]", "Display names: `Last, First`, or the single/institutional name."),
    ("tags", "string[]", "Tag names, exactly as in Zotero."),
    ("collections", "string[]", "Keys of the collections that directly contain the item (not names)."),
];

/// `chunk` members: `(name, type, meaning)`.
const CHUNK_FIELDS: &[(&str, &str, &str)] = &[
    (
        "text",
        "string",
        "The chunk text (Markdown; equations as `$$...$$`, tables as Markdown pipe tables with their caption).",
    ),
    ("heading_path", "string[]", "Enclosing section headings, outermost first."),
    ("pages", "integer[]", "1-based PDF page numbers the chunk spans."),
    ("block_types", "string[]", "MinerU block types in the chunk (`text`, `table`, `equation`, ...)."),
    ("boxes", "object[]", "`{page, bbox}` with `bbox = [x0, y0, x1, y1]` normalised to 0..1."),
    ("ordinal", "integer", "0-based position of the chunk in its document."),
    ("count", "integer", "Number of chunks in the document."),
    ("bibliography", "boolean", "Present (true) only for reference-list chunks."),
    ("images", "string[]", "Result-ZIP entries such as `images/x.png`; present only when the chunk has images."),
    (
        "references",
        "object[]",
        "Equations, figures and tables the text refers to, resolved within the document, as `{kind, label, page, \
         text}` (`kind` is `equation`, `figure` or `table`; `text` is the LaTeX or the caption). At most 8; \
         absent when empty.",
    ),
    ("enrichment", "string", "LLM-written text situating the chunk; present only when enrichment is configured."),
    ("producer_version", "string", "MinerU version that produced the document; present when known."),
];

/// `index` members: `(name, type, meaning)`.
const INDEX_FIELDS: &[(&str, &str, &str)] = &[
    ("fingerprint", "string", "Hash of everything that makes the attachment's points stale; groups its points."),
    (
        "parent_hash",
        "string",
        "Hash of the `zotero.parent_item` root and `links.item`/`links.pdf`; detects metadata edits.",
    ),
    ("chunker_version", "string", "Chunker version that produced the chunk."),
    ("payload_version", "string", "Payload layout version."),
    ("embedding_model", "string", "Embedding model name."),
    ("indexed_at", "string", "RFC 3339 timestamp of indexing."),
];

/// `links` members: `(name, type, meaning)`.
const LINK_FIELDS: &[(&str, &str, &str)] = &[
    ("item", "string", "`zotero://select/{library}/items/{key}`: selects the parent item."),
    ("pdf", "string", "`zotero://open-pdf/{library}/items/{attachment}`: opens the PDF."),
    (
        "pages",
        "string[]",
        "`zotero://open-pdf/...?page=N` for each entry of `chunk.pages`, in order (N is the physical page).",
    ),
];

fn index_kind_label(kind: IndexKind) -> &'static str {
    match kind {
        IndexKind::Keyword => "keyword",
        IndexKind::Integer => "integer",
        IndexKind::FullText => "full-text",
        IndexKind::Bm25Text => "full-text, BM25",
        IndexKind::Bool => "bool",
    }
}

fn indexed_as(path: &str) -> String {
    PAYLOAD_INDEXES
        .iter()
        .find(|(indexed, _)| *indexed == path)
        .map_or_else(|| "no".to_owned(), |(_, kind)| format!("yes ({})", index_kind_label(*kind)))
}

fn table_header(out: &mut String) {
    out.push_str("| Field | Type | Indexed | Meaning |\n|---|---|---|---|\n");
}

fn row(out: &mut String, root: &str, name: &str, kind: &str, meaning: &str) {
    let indexed = indexed_as(&format!("{root}.{name}"));
    let _ = writeln!(out, "| `{name}` | {kind} | {indexed} | {meaning} |");
}

/// Document for `laboro://docs/semantic/point-schema`.
pub(crate) fn point_schema_markdown() -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "# Semantic index point schema\n\n\
         Each Qdrant point is one chunk of a PDF attachment. The collection has one named dense vector, \
         `{DENSE_VECTOR}`. The payload is nested JSON with five roots (payload version `{PAYLOAD_VERSION}`). \
         Dotted names such as `zotero.parent_item.year` are payload paths. Empty values are omitted, so any \
         field may be absent.\n\n## `zotero.parent_item`\n\n\
         Metadata of the parent Zotero item. Native Zotero field names are copied verbatim from the item data \
         (strings unless noted); unknown fields are never copied. See \
         `laboro://docs/zotero/item-types` for which item type has which field.\n\n"
    );
    table_header(&mut out);
    for field in PARENT_FIELDS {
        let kind = if *field == "version" {
            "integer"
        } else {
            "string"
        };
        row(&mut out, "zotero.parent_item", field, kind, &format!("Zotero field `{field}`."));
    }
    for (name, kind, meaning) in PARENT_DERIVED {
        row(&mut out, "zotero.parent_item", name, kind, meaning);
    }
    out.push_str(
        "\n## `zotero.attachment`\n\nThe PDF attachment the chunk comes from; payload names differ from the \
         Zotero field they copy.\n\n",
    );
    table_header(&mut out);
    for (name, field) in ATTACHMENT_FIELDS {
        let kind = if matches!(*name, "mtime" | "version") {
            "integer"
        } else {
            "string"
        };
        row(&mut out, "zotero.attachment", name, kind, &format!("Zotero field `{field}`."));
    }
    out.push_str("\n## `chunk`\n\n");
    table_header(&mut out);
    for (name, kind, meaning) in CHUNK_FIELDS {
        row(&mut out, "chunk", name, kind, meaning);
    }
    out.push_str("\n## `index`\n\nBookkeeping for sync; not useful for search.\n\n");
    table_header(&mut out);
    for (name, kind, meaning) in INDEX_FIELDS {
        row(&mut out, "index", name, kind, meaning);
    }
    out.push_str(
        "\n## `links`\n\nZotero desktop links. They open Zotero on the user's machine (they are not MCP \
         resources); give the user the page link when citing a passage. The library part is `library` for a \
         user library and `groups/{id}` for a group library.\n\n",
    );
    table_header(&mut out);
    for (name, kind, meaning) in LINK_FIELDS {
        row(&mut out, "links", name, kind, meaning);
    }
    out.push_str(
        "\n## Payload indexes\n\nOnly these paths are indexed, so only these can be filtered efficiently:\n\n",
    );
    for (path, kind) in PAYLOAD_INDEXES {
        let _ = writeln!(out, "- `{path}`: {}", index_kind_label(*kind));
    }
    out.push_str(
        "\nThe BM25 index on `chunk.text` serves `keyword` and `hybrid` search (Qdrant 1.20 or newer). Its \
         stemmer and stopwords come from `[search]`; `chunk.text` is not meant for filters.\n",
    );
    out.push_str(
        "\n## Example payload\n\n```json\n{\n  \"zotero\": {\n    \"parent_item\": {\"key\": \"ABCD2345\", \
         \"itemType\": \"journalArticle\", \"title\": \"A Paper\", \"date\": \"March 2019\", \"year\": 2019,\n      \
         \"creators\": [\"Lovelace, Ada\"], \"tags\": [\"nlp\"], \"collections\": [\"COLL0001\"]},\n    \
         \"attachment\": {\"key\": \"ATTACH01\", \"filename\": \"paper.pdf\", \"content_type\": \
         \"application/pdf\", \"md5\": \"d41d8cd98f00b204e9800998ecf8427e\"}\n  },\n  \"chunk\": {\"text\": \
         \"Body text.\", \"heading_path\": [\"2 Methods\"], \"pages\": [3, 4], \"ordinal\": 7, \"count\": 42},\n  \
         \"index\": {\"fingerprint\": \"9f2c...\", \"embedding_model\": \"model\"},\n  \"links\": {\"item\": \
         \"zotero://select/library/items/ABCD2345\", \"pdf\": \"zotero://open-pdf/library/items/ATTACH01\",\n    \
         \"pages\": [\"zotero://open-pdf/library/items/ATTACH01?page=3\", \
         \"zotero://open-pdf/library/items/ATTACH01?page=4\"]}\n}\n```\n",
    );
    out
}

/// Document for `laboro://docs/semantic/filtering`.
pub(crate) fn filtering_markdown() -> String {
    let mut out = String::from(
        "# Filtering `zotero_semantic_search`\n\n\
         Every filter you pass must match (AND); omitted filters do not constrain. Filters apply to the \
         chunk's parent item, so they select chunks of matching items. They apply in every search mode (`dense`, \
         `keyword`, `hybrid`) and only narrow the candidates.\n\n\
         | Input | Payload field | Qdrant condition | Indexed |\n|---|---|---|---|\n",
    );
    let rows: [(&str, &str, &str); 8] = [
        ("`item_keys`", ITEM_KEY, "match any of the keys"),
        ("`item_types`", ITEM_TYPE, "match any of the item types"),
        ("`tags`", TAGS, "match any of the tags"),
        ("`collection_key`", COLLECTIONS, "match the collection key"),
        ("`creator`", CREATORS, "full-text match"),
        ("`year_from`", YEAR, "range `gte`"),
        ("`year_to`", YEAR, "range `lte`"),
        ("`include_bibliography`", BIBLIOGRAPHY, "unless true: `must_not` match `true`"),
    ];
    for (input, path, condition) in rows {
        let _ = writeln!(out, "| {input} | `{path}` | {condition} | {} |", indexed_as(path));
    }
    out.push_str(
        "\n## Pitfalls\n\n\
         - **Year** is derived from the item's `date` (first four-digit run); items whose date has no year are \
         excluded by any year bound. `year_from` and `year_to` are inclusive and independent.\n\
         - **Creator** is a full-text match on display names (`Last, First`): `Lovelace` matches. \
         All words of the value must occur in one creator name, in any order; it is not an exact match.\n\
         - **Tags** are exact strings (case-sensitive); several tags match any, not all.\n\
         - **Collection** takes a collection key, not a name, and matches only items directly in that \
         collection (not sub-collections). Find keys with `zotero_list_collections`.\n\
         - **Item types** use Zotero's internal names such as `journalArticle`; see \
         `laboro://docs/zotero/item-types`.\n\
         - **Bibliography** chunks (reference lists) are excluded unless `include_bibliography` is true.\n\
         - Only indexed paths filter efficiently; see `laboro://docs/semantic/point-schema`.\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_schema_snapshot() {
        insta::assert_snapshot!("semantic-point-schema", point_schema_markdown());
    }

    #[test]
    fn filtering_snapshot() {
        insta::assert_snapshot!("semantic-filtering", filtering_markdown());
    }

    #[test]
    fn every_payload_index_and_filter_path_is_documented() {
        let schema = point_schema_markdown();
        let filtering = filtering_markdown();
        for (path, _) in PAYLOAD_INDEXES {
            assert!(schema.contains(&format!("- `{path}`")), "{path} missing from the index list");
            let (root, name) = path.rsplit_once('.').expect("dotted path");
            let heading = format!("## `{root}`");
            let section = schema.split_once(&heading).expect("root section").1;
            assert!(section.contains(&format!("| `{name}` |")), "{path} has no field row under {root}");
        }
        for path in [ITEM_KEY, ITEM_TYPE, TAGS, COLLECTIONS, CREATORS, YEAR, BIBLIOGRAPHY] {
            assert!(filtering.contains(&format!("`{path}`")), "{path}");
            assert!(filtering.contains("yes ("), "filters are indexed");
        }
    }
}
