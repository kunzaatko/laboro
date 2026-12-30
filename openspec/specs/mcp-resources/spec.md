# mcp-resources Specification

## Purpose

Expose read-only MCP resources that let a model learn how to use Laboro and read what it retrieved: server instructions, documentation generated from code constants, the Zotero schema and the configured retrieval profiles, and cached MinerU pages and images linked from search hits.

## Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL describe how the tools relate, not repeat their descriptions: the reading flow (search, get items, outline, section, cite with the page link), the filter field names and that filters take collection keys, the write workflow for papers with identifiers (look up with `add`, then move a standalone PDF under the new item), that writes happen only when asked, every retrieval profile as `name: description` with the default marked and, for a profile that cannot run, why; without semantic search, why it cannot run.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, `zotero_read_document`, `zotero_lookup_identifier` and each configured profile
- **AND** the capabilities include resources

#### Scenario: A profile's key is missing
- **WHEN** the server starts without the API key variable of a profile's reranker
- **THEN** that profile's line in the instructions names the variable

### Requirement: Semantic documentation SHALL derive from code constants
`laboro://docs/semantic/point-schema` and `laboro://docs/semantic/filtering` SHALL be `text/markdown` documents generated from the payload index list, parent field allowlist, attachment field mapping and filter field table used by the code.

#### Scenario: Point schema
- **WHEN** `laboro://docs/semantic/point-schema` is read
- **THEN** it describes the roots `zotero.parent_item`, `zotero.attachment`, `chunk` and `index`, every field with type and meaning, which fields are indexed, and an example

#### Scenario: Filtering
- **WHEN** `laboro://docs/semantic/filtering` is read
- **THEN** it describes the filter structure, the conditions each field type accepts, every field with its type, levels and where its values come from, examples, the bibliography exclusion and the caveats: subcollections are not included, filters see the last sync, passage fields match nothing on paper points, tags are case-sensitive

### Requirement: Item-type documentation SHALL come from the Zotero schema
`laboro://docs/zotero/item-types` SHALL list item types with labels. `laboro://docs/zotero/item-types/{item_type}/fields` SHALL list that type's fields in order with base-field mapping and its creator types. The schema SHALL be fetched from the local API, then the web API, once per process.

#### Scenario: Known item type
- **WHEN** the fields resource of `journalArticle` is read
- **THEN** it returns Markdown with its fields in schema order and its creator types

#### Scenario: Unknown item type
- **WHEN** the fields resource of an unknown type is read
- **THEN** the server returns a resource-not-found error that points at `laboro://docs/zotero/item-types`

### Requirement: Content resources SHALL be served from the cache only
`laboro://items/{item_key}/abstract` and the attachment resources `document`, `sections`, `sections/{section}`, `pages/{page}` and `images/{image_name}` SHALL never trigger extraction; the attachment resolves through its Zotero `md5` and the configured MinerU options to the cached result ZIP. `fulltext` SHALL return Zotero's full text. A resource that does not exist SHALL be an invalid-params error (-32602).

#### Scenario: Cache miss
- **WHEN** the attachment has no valid cache entry
- **THEN** the read fails with an invalid-params error suggesting `laboro index sync --item <key>`

#### Scenario: Document and abstract
- **WHEN** `document` is read for a cached attachment
- **THEN** the cached `markdown.md` is returned as `text/markdown` with its image links rewritten to resource URIs
- **AND** `abstract` returns `abstractNote` as `text/plain`, or not found when it is empty

### Requirement: Page resources SHALL render one page as Markdown
`pages/{page}` SHALL use a 1-based page number and return as `text/markdown` the span of MinerU's Markdown that holds that page's blocks, from its first block to the next page's. A page outside the document SHALL be not found.

#### Scenario: Page text
- **WHEN** page 1 of a cached attachment is read
- **THEN** the result contains its headings as `#`-prefixed lines and its text blocks, and no furniture

#### Scenario: Out of range
- **WHEN** page 0 or a page past the last page is read
- **THEN** the read fails with a resource-not-found error

### Requirement: Image resources SHALL validate names
`images/{image_name}` SHALL return the ZIP entry `images/{image_name}` as a blob whose mime type follows the extension (png, jpg, jpeg, gif, webp). Names containing `/`, `\` or `..`, or with another extension, SHALL be rejected.

#### Scenario: Image blob
- **WHEN** an existing PNG image name is read
- **THEN** the result is a base64 blob with mime type `image/png`

#### Scenario: Traversal
- **WHEN** the image name contains `..`, `/` or `\`
- **THEN** the read fails with an invalid-params error and no ZIP entry is opened

### Requirement: Search hits SHALL link their resources
Each chunk hit with an attachment key SHALL include `resources` (its image URIs, and with `detail = "full"` its page URIs) and `section`, the URI of the section that holds the chunk when the extraction is cached. Each document hit SHALL include `attachments`: its PDF attachments with key and outline URI. Content and documentation resources SHALL use the `laboro://` scheme.

#### Scenario: Hit links
- **WHEN** a full-detail hit has attachment `ATT1`, pages 3 and 4, image `images/a.png` and heading path `["2 Methods", "2.1 Data"]`
- **THEN** `resources` lists `laboro://attachments/ATT1/pages/3`, `.../pages/4` and `laboro://attachments/ATT1/images/a.png`
- **AND** `section` is `laboro://attachments/ATT1/sections/2.1` when those headings are the first section and its first subsection

#### Scenario: Concise hit links
- **WHEN** the same hit is returned with the default detail
- **THEN** `resources` lists only `laboro://attachments/ATT1/images/a.png`

#### Scenario: Old scheme
- **WHEN** a client reads `zotero://attachments/ATT1/pages/3`
- **THEN** the server answers that the resource does not exist

### Requirement: Retrieval profiles SHALL be documented from the configuration
`laboro://docs/semantic/retrieval-profiles` SHALL be a `text/markdown` document generated from the loaded configuration: per profile its description, index, prefetch vectors with their composition (level, blocks, context or fields, model), fusion, rerank, grouping and documents stage, the hit fields it returns, and its cost (query embeddings, rerank and extra queries).

#### Scenario: Choosing a profile
- **WHEN** the resource is read with profiles `hybrid` and `papers`
- **THEN** it explains that `papers` returns one document hit per item without pages, and that `hybrid` returns passages

### Requirement: The outline SHALL disclose structure and sizes
`laboro://attachments/{key}/sections` SHALL return Markdown without body text: the sizes of `document` and of Zotero's `fulltext` when present, the page count and counts, then the heading tree. Each entry SHALL show its position, printed heading, page range, size in ≈ tokens, own size when it has subsections, and the number of images, tables and equations; those are counted, not sized.

#### Scenario: Outline of a paper
- **WHEN** the outline of an extraction with headings `1 Introduction`, `2 Methods`, `2.1 Data` is read
- **THEN** it lists positions `1`, `2` and `2.1` with those headings, their pages and sizes, and text before the first heading as `0`

### Requirement: Section resources SHALL render one section
`sections/{section}` SHALL take a position in the heading tree (`2.3` is the third subsection of the second top-level section; `0` is the text before the first heading) and return the section's heading and own text as Markdown, followed by its subsections with the outline's summary line. An unknown position SHALL be not found and point at the outline.

#### Scenario: Descending
- **WHEN** section `2` with subsection `2.1` is read
- **THEN** the result holds section 2's own text and a summary line for `2.1`, not the text of `2.1`

### Requirement: Markdown SHALL link images as resources
Every Markdown the server returns from an extraction SHALL link images by their `laboro://attachments/{key}/images/{name}` URI instead of MinerU's relative `images/{name}`, keeping MinerU's alt text.

#### Scenario: Figure on a page
- **WHEN** MinerU's Markdown of a page holds `![](images/f1.jpg)`
- **THEN** the page Markdown holds `![](laboro://attachments/{key}/images/f1.jpg)` instead

### Requirement: Returned Markdown SHALL be MinerU's Markdown
For MinerU's `standard` tier, the text of a section, a page and the document, from resources and from `zotero_read_document`, SHALL be equivalent to MinerU's `markdown.md` for that span: the same blocks in the same order with the same text, headings, tables, equations and image references (modulo the `laboro://` rewrite), apart from the parts the server adds (subsection summaries, continuation notices). Whitespace that does not change the Markdown structure MAY differ.

#### Scenario: Section is a slice
- **WHEN** section `2.1` is read and the image links and added parts are undone
- **THEN** the text is equivalent to `markdown.md` from the `2.1` heading to the next heading

#### Scenario: Sections cover the document
- **WHEN** the own texts of all sections are concatenated in outline order
- **THEN** the result is equivalent to the document

### Requirement: Facets SHALL list indexed values
`laboro://search/facets/{field}{?profile}` SHALL return, for a keyword or integer filter field of the profile's index (the default profile when omitted), at most 1,000 values with their counts, most frequent first, and whether more exist: over document points when the index holds them, otherwise over chunks, saying which. Other fields SHALL be rejected with the list of facetable fields.

#### Scenario: Tags in the index
- **WHEN** `laboro://search/facets/tags` is read and the index holds document points
- **THEN** each tag of an indexed item is listed with the number of indexed items carrying it

### Requirement: The figures resource SHALL list figures and tables
`laboro://attachments/{key}/figures` SHALL return Markdown listing every figure, chart and table of the cached extraction in document order: its kind, page, caption and, when it has one, its image URI; no body text and no table rows.

#### Scenario: Figures of a paper
- **WHEN** the figures of an extraction with two figures and one table are read
- **THEN** the result has three entries with their pages and captions, and the figures' image URIs
