## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL contrast native Zotero tools with `zotero_semantic_search`, list every retrieval profile as `name: description` with the default marked, describe the reading flow (hit, section, outline, document) with the size disclosure and response limit, and name the documentation resource URIs.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, `zotero_read_document`, each configured profile and `laboro://docs/semantic/retrieval-profiles`
- **AND** the capabilities include resources

### Requirement: Content resources SHALL be served from the cache only
`laboro://items/{item_key}/abstract` and the attachment resources `document`, `sections`, `sections/{section}`, `pages/{page}` and `images/{image_name}` SHALL never trigger extraction; the attachment resolves through its Zotero `md5` and the configured MinerU options to the cached result ZIP. `fulltext` SHALL return Zotero's full text.

#### Scenario: Cache miss
- **WHEN** the attachment has no valid cache entry
- **THEN** the read fails with a resource-not-found error suggesting `laboro index sync --item <key>`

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

### Requirement: Search hits SHALL link their resources
Each chunk hit with an attachment key SHALL include `resources` (its page and image URIs) and `section`, the URI of the section that holds the chunk when the extraction is cached. Each document hit SHALL include `attachments`: its PDF attachments with key and outline URI. Content and documentation resources SHALL use the `laboro://` scheme.

#### Scenario: Hit links
- **WHEN** a hit has attachment `ATT1`, pages 3 and 4, image `images/a.png` and heading path `["2 Methods", "2.1 Data"]`
- **THEN** `resources` lists `laboro://attachments/ATT1/pages/3`, `.../pages/4` and `laboro://attachments/ATT1/images/a.png`
- **AND** `section` is `laboro://attachments/ATT1/sections/2.1` when those headings are the first section and its first subsection

#### Scenario: Old scheme
- **WHEN** a client reads `zotero://attachments/ATT1/pages/3`
- **THEN** the server answers that the resource does not exist

## ADDED Requirements

### Requirement: The outline SHALL disclose structure and sizes
`laboro://attachments/{key}/sections` SHALL return Markdown without body text: the sizes of `document` and of Zotero's `fulltext` when present, the page count and counts, then the heading tree. Each entry SHALL show its position, printed heading, page range, size (≈ tokens and characters), own size when it has subsections, and the number of images, tables and equations; those are counted, not sized.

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
