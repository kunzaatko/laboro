//! Markdown documentation of the Qdrant point schema, the search filters and the configured
//! retrieval profiles.
//!
//! The documents are generated from the constants the code itself uses (the payload index list,
//! the parent and attachment field lists, the filter-field table) and from the loaded
//! configuration, so they cannot drift from the implementation. Only the prose meaning of the
//! chunk and index fields lives here.

use std::fmt::Write as _;

use crate::semantic::filter::{FIELDS, FieldType, MAX_CONDITIONS, MAX_DEPTH};
use crate::semantic::index::PAYLOAD_VERSION;
use crate::semantic::payload::{ATTACHMENT_FIELDS, PARENT_FIELDS};
use crate::semantic::profiles::{Composition, ContextPart, Level, Profiles, RetrievalProfile, VectorKind};
use crate::semantic::qdrant::{IndexKind, PAYLOAD_INDEXES};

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
    (
        "element_descriptions",
        "string[]",
        "One line per described equation run, figure or table of the chunk (`Equation (3): ...`); present only \
         when elements were described.",
    ),
    ("producer_version", "string", "MinerU version that produced the document; present when known."),
];

/// `element` members: `(name, type, meaning)`.
const ELEMENT_FIELDS: &[(&str, &str, &str)] = &[
    (
        "kind",
        "string",
        "`equation` (a run of consecutive display equations), `figure` (MinerU `image` and `chart` blocks) or `table`.",
    ),
    (
        "labels",
        "string[]",
        "The equation tags of the run, or the figure or table number, as `chunk.references` give them; empty when \
         unnumbered.",
    ),
    (
        "content",
        "string",
        "A run's LaTeX (one equation per line), a figure's captions (panels joined), or a table's caption, Markdown \
         rows and footnotes.",
    ),
    (
        "description",
        "string",
        "LLM-written description (enrichment targets `equations`, `figures`, `tables`); absent otherwise.",
    ),
    ("image", "string", "Result-ZIP entry of a figure's or table's image, such as `images/x.jpg`; absent when none."),
    ("page", "integer", "1-based PDF page."),
    ("bbox", "number[]", "`[x0, y0, x1, y1]` normalised to 0..1; absent when unknown."),
    ("heading_path", "string[]", "Enclosing section headings, outermost first."),
    ("ordinal", "integer", "0-based position of the element in its document."),
];

/// `index` members: `(name, type, meaning)`.
const INDEX_FIELDS: &[(&str, &str, &str)] = &[
    (
        "level",
        "string",
        "`chunk` (a passage of a PDF), `equation`, `figure`, `table` (an element of a PDF) or `document` (an item, \
         from its metadata).",
    ),
    (
        "chunk_id",
        "string",
        "The point ID of the chunk the point belongs to: its own on a chunk point, the chunk holding it on an \
         element point (the first, for a split table); absent on document points. Searches that include elements \
         group by it.",
    ),
    (
        "fingerprint",
        "string",
        "Hash of everything that makes the attachment's (or item's) points stale; groups its points.",
    ),
    (
        "parent_hash",
        "string",
        "Hash of the `zotero.parent_item` root and `links.item`/`links.pdf`; detects metadata edits.",
    ),
    ("chunker_version", "string", "Chunker version that produced the point; attachment points only."),
    ("payload_version", "string", "Payload layout version."),
    ("indexed_at", "string", "RFC 3339 timestamp of indexing."),
    (
        "usage",
        "object",
        "Model usage that produced the point, as `{vectors: {name: {tokens, cost}}, enrichment: {target: \
         {input_tokens, cached_input_tokens, cache_write_tokens, output_tokens, cost}}}` (a chunk's element \
         descriptions count for it); batch usage is split over its inputs, \
         unreported values are absent and absent cached or cache-write tokens are zero (parts of `input_tokens`).",
    ),
];

/// `links` members: `(name, type, meaning)`.
const LINK_FIELDS: &[(&str, &str, &str)] = &[
    ("item", "string", "`zotero://select/{library}/items/{key}`: selects the parent item."),
    ("pdf", "string", "`zotero://open-pdf/{library}/items/{attachment}`: opens the PDF; attachment points only."),
    (
        "pages",
        "string[]",
        "`zotero://open-pdf/...?page=N` for each entry of `chunk.pages` in order, or for `element.page` (N is \
         the physical page); attachment points only.",
    ),
];

fn index_kind_label(kind: IndexKind) -> &'static str {
    match kind {
        IndexKind::Keyword => "keyword",
        IndexKind::Integer => "integer",
        IndexKind::FullText => "full-text",
        IndexKind::Bool => "bool",
        IndexKind::Datetime => "datetime",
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
         Each configured index is one Qdrant collection. A point is one chunk of a PDF attachment \
         (`index.level = \"chunk\"`, five payload roots), one display-equation run, figure or table of it \
         (`index.level` `equation`, `figure` or `table`: an `element` root instead of `chunk`) or one Zotero item \
         (`index.level = \"document\"`, only the `zotero.parent_item`, `index` and `links` roots). Points carry the named vectors of their \
         index (dense or BM25) that apply to their level; `laboro://docs/semantic/retrieval-profiles` lists \
         them. The payload is nested JSON (payload version `{PAYLOAD_VERSION}`). Dotted names such as \
         `zotero.parent_item.year` are payload paths. Empty values are omitted, so any field may be \
         absent.\n\n## `zotero.parent_item`\n\n\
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
        "\n## `zotero.attachment`\n\nThe PDF attachment the point comes from (chunk and element points); \
         payload names differ from the Zotero field they copy.\n\n",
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
    out.push_str("\n## `chunk`\n\nChunk points only.\n\n");
    table_header(&mut out);
    for (name, kind, meaning) in CHUNK_FIELDS {
        row(&mut out, "chunk", name, kind, meaning);
    }
    out.push_str(
        "\n## `element`\n\nEquation, figure and table points only. The element is also part of the chunk \
         whose point ID is its `index.chunk_id`.\n\n",
    );
    table_header(&mut out);
    for (name, kind, meaning) in ELEMENT_FIELDS {
        row(&mut out, "element", name, kind, meaning);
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
        "\nKeyword search uses BM25 vectors that Qdrant computes from each vector's text, not a payload index; \
         `chunk.text` is not meant for filters.\n",
    );
    out.push_str(
        "\n## Example payload\n\n```json\n{\n  \"zotero\": {\n    \"parent_item\": {\"key\": \"ABCD2345\", \
         \"itemType\": \"journalArticle\", \"title\": \"A Paper\", \"date\": \"March 2019\", \"year\": 2019,\n      \
         \"creators\": [\"Lovelace, Ada\"], \"tags\": [\"nlp\"], \"collections\": [\"COLL0001\"]},\n    \
         \"attachment\": {\"key\": \"ATTACH01\", \"filename\": \"paper.pdf\", \"content_type\": \
         \"application/pdf\", \"md5\": \"d41d8cd98f00b204e9800998ecf8427e\"}\n  },\n  \"chunk\": {\"text\": \
         \"Body text.\", \"heading_path\": [\"2 Methods\"], \"pages\": [3, 4], \"ordinal\": 7, \"count\": 42},\n  \
         \"index\": {\"level\": \"chunk\", \"chunk_id\": \"5c1e...\", \"fingerprint\": \"9f2c...\"},\n  \"links\": {\"item\": \
         \"zotero://select/library/items/ABCD2345\", \"pdf\": \"zotero://open-pdf/library/items/ATTACH01\",\n    \
         \"pages\": [\"zotero://open-pdf/library/items/ATTACH01?page=3\", \
         \"zotero://open-pdf/library/items/ATTACH01?page=4\"]}\n}\n```\n",
    );
    out
}

/// Filter examples of `laboro://docs/semantic/filtering`: `(what it does, filter)`.
const FILTER_EXAMPLES: &[(&str, &str)] = &[
    ("Items directly in one collection", r#"{"must": [{"key": "collections", "match": {"value": "COLL0001"}}]}"#),
    ("Published in 2020 or later", r#"{"must": [{"key": "year", "range": {"gte": 2020}}]}"#),
    (
        "Tagged `ml` but not `survey`",
        r#"{"must": [{"key": "tags", "match": {"value": "ml"}}], "must_not": [{"key": "tags", "match": {"value": "survey"}}]}"#,
    ),
    ("A creator", r#"{"must": [{"key": "creators", "match": {"text": "Lovelace"}}]}"#),
    (
        "Papers added since 1 December 2026",
        r#"{"must": [{"key": "date_added", "range": {"gte": "2026-12-01T00:00:00Z"}}]}"#,
    ),
    (
        "Passages in Results sections of journal articles or conference papers",
        r#"{"must": [{"key": "section", "match": {"text": "results"}}, {"key": "item_type", "match": {"any": ["journalArticle", "conferencePaper"]}}]}"#,
    ),
];

/// Document for `laboro://docs/semantic/filtering`, generated from the filter-field table.
pub(crate) fn filtering_markdown() -> String {
    let mut out = format!(
        "# Filtering `zotero_semantic_search`\n\n\
         `filter` narrows a search to the points that match it, before ranking, in every retrieval profile. It \
         has Qdrant's filter structure over the field names below (not payload paths):\n\n\
         - `must`: conditions that must all hold (AND);\n\
         - `should`: conditions of which at least one must hold (OR);\n\
         - `must_not`: conditions none of which may hold (NOT);\n\
         - `min_should`: `{{\"conditions\": [...], \"min_count\": N}}`, at least N of the conditions hold.\n\n\
         The parts that are present must all hold. A condition is one of:\n\n\
         - `{{\"key\": FIELD, \"match\": {{\"value\": V}}}}`: equals V (a list field: contains V);\n\
         - `{{\"key\": FIELD, \"match\": {{\"any\": [V, ...]}}}}`: equals any of the values;\n\
         - `{{\"key\": FIELD, \"match\": {{\"except\": [V, ...]}}}}`: equals none of them;\n\
         - `{{\"key\": FIELD, \"match\": {{\"text\": \"words\"}}}}`: contains every word, in any order and case;\n\
         - `{{\"key\": FIELD, \"range\": {{\"gte\": A, \"lt\": B}}}}`: with `gt`, `gte`, `lt`, `lte`; numbers, or \
         RFC 3339 date-times such as `2026-12-01T00:00:00Z` or dates such as `2026-12-01` (midnight UTC);\n\
         - `{{\"is_empty\": {{\"key\": FIELD}}}}`: the field is absent or empty;\n\
         - a nested filter, such as `{{\"should\": [...]}}`.\n\n\
         Filters nest at most {MAX_DEPTH} levels deep (the outer filter is the first) and hold at most \
         {MAX_CONDITIONS} conditions in all. A filter that does not fit is rejected with the position of the \
         problem, such as `filter.must[1]`, and nothing is searched.\n\n\
         ## Conditions by field type\n\n\
         | Type | Accepts |\n|---|---|\n"
    );
    for kind in
        [FieldType::Keyword, FieldType::KeywordList, FieldType::Integer, FieldType::Datetime, FieldType::FullText]
    {
        let accepts: Vec<String> = kind.accepts().iter().map(|condition| format!("`{condition}`")).collect();
        let _ = writeln!(out, "| {} | {} |", kind.label(), accepts.join(", "));
    }
    out.push_str(
        "\n## Fields\n\nLevels say which points carry the field: `all` (passages, their equations, figures and \
         tables, and papers) or `chunk, element` (passages and their elements only).\n\n\
         | Field | Type | Levels | Payload paths | Values |\n|---|---|---|---|---|\n",
    );
    for field in FIELDS {
        let paths: Vec<String> = field.paths.iter().map(|path| format!("`{path}`")).collect();
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} |",
            field.name,
            field.kind.label(),
            field.levels.label(),
            paths.join(", "),
            field.values
        );
    }
    out.push_str(&format!(
        "\nA field with several paths matches when any of them matches, and is empty when all of them are. \
         `laboro://search/facets/{{field}}` lists the values of a keyword, keyword-list or integer field in the \
         index with their counts, at most {FACET_LIMIT} values, most frequent first; `truncated` is true when there \
         are more.\n\n## Examples\n\n",
        FACET_LIMIT = crate::semantic::search::FACET_LIMIT,
    ));
    for (what, filter) in FILTER_EXAMPLES {
        let _ = writeln!(out, "- {what}: `{filter}`");
    }
    out.push_str(
        "\n## Caveats\n\n\
         - A collection does not include its subcollections: list the child keys from \
         `zotero_list_collections` with `match.any`.\n\
         - Filters see the library as of the last `laboro index sync`: items, tags and collections changed since \
         are not seen until the next sync.\n\
         - `section` and `page` exist only on passages, so on a profile of paper points they match nothing.\n\
         - Tags are case-sensitive and match exactly.\n\
         - `match.except` holds when the field has a value other than those listed: on a list field any other \
         element is enough, and a point without the field never matches. To exclude items carrying a tag, put \
         `match.value` under `must_not`.\n\
         - Bibliography chunks (reference lists) are excluded unless `include_bibliography` is true; that \
         exclusion is added to your filter, not part of it.\n\
         - `year` is absent when the item's date has no year, so a year range leaves such items out.\n",
    );
    out
}

/// `what`, followed by its context lines when there are any.
fn with_lines(what: String, context: &[ContextPart]) -> String {
    if context.is_empty() {
        what
    } else {
        let lines: Vec<&str> = context.iter().map(|part| part.as_str()).collect();
        format!("{what}, after context lines: {}", lines.join(", "))
    }
}

/// One line describing what a vector embeds.
fn composition(profiles: &Profiles, vector: &str) -> String {
    let Some(config) = profiles.vectors.get(vector) else {
        return format!("`{vector}`");
    };
    let kind = match &config.kind {
        VectorKind::Dense {
            ..
        } => match profiles.endpoint(config) {
            Some(endpoint) => format!("dense, model `{}`", endpoint.model),
            None => "dense".to_owned(),
        },
        VectorKind::Bm25(bm25) => format!("BM25 keywords, language `{}`", bm25.language),
    };
    let what = match &config.composition {
        Composition::Chunk {
            blocks,
            context,
        } => {
            let blocks = blocks.as_ref().map_or_else(
                || "every block type".to_owned(),
                |blocks| {
                    format!(
                        "block types {}",
                        blocks.iter().map(|block| format!("`{block}`")).collect::<Vec<_>>().join(", ")
                    )
                },
            );
            with_lines(format!("chunk text of {blocks}"), context)
        }
        Composition::Document {
            fields,
        } => format!("item fields {}", fields.iter().map(|field| format!("`{field}`")).collect::<Vec<_>>().join(", ")),
        Composition::Element {
            level,
            parts,
            context,
        } => {
            let parts: Vec<&str> = parts.iter().map(|part| part.as_str()).collect();
            with_lines(format!("the {} of each {}", parts.join(" and "), level.as_str()), context)
        }
        Composition::Image {
            level,
        } => format!("the image of each {} (the query is embedded as text)", level.as_str()),
    };
    format!("`{vector}` ({}-level, {kind}): {what}", config.level().as_str())
}

/// The hit fields a profile returns, by the levels it searches.
fn hit_fields(profile: &RetrievalProfile) -> String {
    const PASSAGES: &str = "passages: `level = \"chunk\"` hits with `attachment_key`, `heading_path`, `pages`, `text`, \
                            `references` and page links";
    let levels: std::collections::BTreeSet<Level> = profile.prefetch.iter().map(|prefetch| prefetch.level).collect();
    let mut kinds: Vec<&str> = levels
        .iter()
        .filter_map(|level| match level {
            Level::Equation => Some("equations"),
            Level::Figure => Some("figures"),
            Level::Table => Some("tables"),
            Level::Chunk | Level::Document => None,
        })
        .collect();
    let elements = match kinds.len() {
        0 => None,
        1 => kinds.pop().map(str::to_owned),
        _ => kinds.pop().map(|last| format!("{} and {last}", kinds.join(", "))),
    };
    let mut described: Vec<String> = Vec::new();
    if levels.contains(&Level::Chunk) || elements.is_some() {
        described.push(match &elements {
            Some(elements) => format!(
                "{PASSAGES}, found by their text and by their {elements}; `matched` lists the {elements} of a \
                 passage that matched (`kind`, `labels`, `content`, `description`, `page`, and the `image` resource \
                 of a figure or table), at most {} per passage",
                crate::semantic::search::GROUP_SIZE
            ),
            None => PASSAGES.to_owned(),
        });
    }
    if levels.contains(&Level::Document) {
        described.push(
            "papers: `level = \"document\"` hits with the item fields and `abstract`, no pages or text, one per item"
                .to_owned(),
        );
    }
    match described.as_slice() {
        [one] => one.clone(),
        several => format!("mixed, check each hit's `level`: {}", several.join("; ")),
    }
}

/// Document for `laboro://docs/semantic/retrieval-profiles`, generated from the configuration.
pub(crate) fn retrieval_profiles_markdown(profiles: &Profiles) -> String {
    let mut out = String::from(
        "# Retrieval profiles\n\n\
         `zotero_semantic_search` runs one retrieval profile per call: pass its name as `profile`. Profiles \
         differ in what they search (passages or papers), which vectors they combine and what they cost. \
         Choose by the question; every profile returns hits unless a relevance threshold drops them.\n",
    );
    let Some(retrieval) = &profiles.retrieval else {
        out.push_str("\nNo retrieval profile is configured, so semantic search is unavailable.\n");
        return out;
    };
    for profile in retrieval.profiles.values() {
        let default = if profile.name == retrieval.default {
            " (default)"
        } else {
            ""
        };
        let _ = write!(out, "\n## `{}`{default}\n\n{}\n\n", profile.name, profile.description);
        let _ = writeln!(out, "- **Returns:** {}.", hit_fields(profile));
        let _ = writeln!(out, "- **Index:** `{}`.", profile.index);
        if let Some(stage) = &profile.documents {
            let _ = writeln!(
                out,
                "- **Papers first:** the {} best items by {} restrict the search to their passages.",
                stage.candidates,
                composition(profiles, &stage.vector)
            );
        }
        out.push_str("- **Searches:**\n");
        for prefetch in &profile.prefetch {
            let _ =
                writeln!(out, "  - {} ({} candidates)", composition(profiles, &prefetch.vector), prefetch.candidates);
        }
        if let Some(fusion) = &profile.fusion {
            let _ = writeln!(out, "- **Fusion:** {fusion}; `score` is the fused score.");
        } else if let [prefetch] = profile.prefetch.as_slice() {
            let score = match profiles.vectors.get(&prefetch.vector).map(|vector| &vector.kind) {
                Some(VectorKind::Bm25(_)) => "the BM25 score",
                _ => "the cosine similarity",
            };
            let _ = writeln!(out, "- **Score:** {score}.");
        }
        if let Some(stage) = &profile.rerank {
            let parts: Vec<&str> = stage.text.iter().map(|part| part.as_str()).collect();
            let _ = writeln!(
                out,
                "- **Rerank:** the top {} candidates are reordered by reranker `{}` from {}; `score` is the reranker's.",
                stage.candidates,
                stage.reranker,
                parts.join(", ")
            );
            if let Some(threshold) = stage.min_relevance {
                let _ = writeln!(
                    out,
                    "- **Threshold:** hits scoring below {threshold} are dropped, so the profile may return fewer \
                     hits or none; an empty result means nothing in the library reached that relevance."
                );
            }
        }
        if crate::semantic::search::is_grouped(profile) {
            out.push_str(
                "- **Grouping:** points are grouped by the chunk that holds them, so an equation, figure or table \
                 returns its passage; a passage scores as its best point.\n",
            );
        }
        if profile.group_by_item {
            out.push_str("- **Grouping:** one hit per item (its best point).\n");
        }
        let embeddings = profile
            .prefetch
            .iter()
            .map(|prefetch| prefetch.vector.as_str())
            .chain(profile.documents.as_ref().map(|stage| stage.vector.as_str()))
            .filter_map(|vector| match &profiles.vectors.get(vector)?.kind {
                VectorKind::Dense {
                    embedding,
                } => Some(embedding.as_str()),
                VectorKind::Bm25(_) => None,
            })
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let mut cost = vec![match embeddings {
            0 => "no query embedding".to_owned(),
            1 => "one query embedding".to_owned(),
            count => format!("{count} query embeddings"),
        }];
        cost.push(if profile.documents.is_some() {
            "two Qdrant queries".to_owned()
        } else {
            "one Qdrant query".to_owned()
        });
        if profile.rerank.is_some() {
            cost.push("one rerank request".to_owned());
        }
        let _ = writeln!(out, "- **Cost:** {}.", cost.join(", "));
    }
    out.push_str(
        "\nFilters (`laboro://docs/semantic/filtering`) apply in every profile. Scores compare only within one \
         response.\n",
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
    fn every_payload_index_is_documented() {
        let schema = point_schema_markdown();
        for (path, _) in PAYLOAD_INDEXES {
            assert!(schema.contains(&format!("- `{path}`")), "{path} missing from the index list");
            let (root, name) = path.rsplit_once('.').expect("dotted path");
            let heading = format!("## `{root}`");
            let section = schema.split_once(&heading).expect("root section").1;
            assert!(section.contains(&format!("| `{name}` |")), "{path} has no field row under {root}");
        }
    }

    #[test]
    fn filter_examples_pass_validation() {
        for (what, filter) in FILTER_EXAMPLES {
            let value: serde_json::Value = serde_json::from_str(filter).expect("JSON");
            crate::semantic::filter::check(&value).unwrap_or_else(|error| panic!("{what}: {error}"));
        }
    }
}
