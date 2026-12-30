# semantic-point-payload Specification

## Purpose

Define what an indexed point is: how MinerU documents are chunked, what text is embedded, how point IDs are derived, and the payload each point carries, so that points are deterministic and self-describing.

## Requirements

### Requirement: Chunks SHALL follow document structure
The chunker SHALL process blocks in page and reading order and maintain a heading path from `paragraph_title` blocks. Chunks SHALL never span a heading boundary. The chunker SHALL first build atomic units from blocks and then pack the units into chunks. For identical input, chunking options and chunker version, chunks SHALL be deterministic.

#### Scenario: Size limits
- **WHEN** consecutive units of one section are packed
- **THEN** a chunk grows until adding the next unit would exceed `[chunking].target_chars` (default 1,600)
- **AND** a unit longer than `target_chars` but within `max_chars` (default 3,200) is a chunk of its own
- **AND** a unit longer than `max_chars` is split: text at sentence, then whitespace boundaries, repeating the previous piece's last sentence; lists between items; tables by row groups; equation groups never inside an equation

#### Scenario: Heading boundaries
- **WHEN** a section "2 Methods" is followed by two paragraphs and "3 Results"
- **THEN** the paragraphs form chunks with heading path `["2 Methods"]` and no chunk mixes text from both sections

#### Scenario: Heading depth from numbering
- **WHEN** MinerU reports `2 Methods`, `2.1 Data` and `2.2 Model` all at level 2
- **THEN** the heading path of text under `2.2 Model` is `["2 Methods", "2.2 Model"]`

#### Scenario: Document title
- **WHEN** a `doc_title` block is encountered after a heading
- **THEN** the heading stack is reset and the title is not part of any heading path

#### Scenario: Title that opens the document
- **WHEN** no heading precedes the first `doc_title`
- **THEN** the title is the text of a front-matter chunk and is not part of any heading path

#### Scenario: Very long paragraph
- **WHEN** one paragraph has 7,000 characters
- **THEN** it is split into chunks each at most `max_chars` long, at sentence boundaries where possible

#### Scenario: Short section remainder
- **WHEN** the last chunk of a section is shorter than `min_chars` (default 300) and fits into the previous chunk of the same section within `max_chars`
- **THEN** it is merged into that chunk

### Requirement: Bibliography chunks SHALL be marked
A chunk SHALL be marked `chunk.bibliography: true` when it contains a block of type `ref_text` or when its nearest heading (the last `heading_path` element) is a bibliography title. The marker SHALL be omitted when false.

#### Scenario: Bibliography heading
- **WHEN** the nearest heading is `7. References`, `VII. REFERENCES`, `Bibliography`, `Literature Cited`, `Works Cited`, `Literatur` or `Références`, compared case-insensitively and ignoring leading numbering
- **THEN** the chunk has `chunk.bibliography: true`

#### Scenario: Reference block
- **WHEN** a chunk contains a `ref_text` block
- **THEN** the chunk has `chunk.bibliography: true`

### Requirement: Embedded text SHALL carry context
For each vector, the embedded text SHALL be the vector's `context` lines in fixed order (title, abstract, headings, enrichment, references), each on its own line when non-empty, then a blank line and the content of the chunk's units whose block type is in the vector's `blocks`. A chunk whose text is empty for every vector of its index SHALL get no point. A dense vector's endpoint `document_prefix` SHALL be prepended. The stored `chunk.text` SHALL be the full chunk text.

#### Scenario: No headings
- **WHEN** a document has no headings and no enrichment, and the vector's context is `["title", "headings"]`
- **THEN** the embedded text is the title, a blank line, and the chunk text

#### Scenario: Body only
- **WHEN** a vector has `context = []` and default `blocks`
- **THEN** the embedded text is the chunk text alone

#### Scenario: Selected blocks
- **WHEN** a chunk holds a paragraph and a table, and the vector's `blocks = ["table"]`
- **THEN** the embedded text contains the table and not the paragraph

#### Scenario: Empty selection
- **WHEN** a chunk holds no unit of the vector's `blocks`
- **THEN** the point has no value for that vector

#### Scenario: Default parts
- **WHEN** a vector has `context = ["title", "headings", "enrichment"]` and a chunk has heading path `["2 Methods", "2.1 Data"]` and no enrichment
- **THEN** the embedded text is the title, `2 Methods > 2.1 Data`, a blank line, and the chunk text

#### Scenario: References embedded
- **WHEN** a vector's `context` contains `references` and the chunk refers to equation 3
- **THEN** the embedded text contains a line `Equation (3): ` followed by its LaTeX before the blank line

### Requirement: Point IDs SHALL be deterministic UUIDv5
Each point ID SHALL be UUIDv5 in a fixed application namespace. A chunk point's name SHALL be `"{library_type}:{library_id}:chunk:{attachment_key}:{fingerprint}:{ordinal}"`; a document point's name SHALL be `"{library_type}:{library_id}:document:{item_key}:{fingerprint}"`.

#### Scenario: Rerun
- **WHEN** the same attachment with the same fingerprint is indexed twice
- **THEN** the same point IDs are written

### Requirement: Payloads SHALL have five roots
Each point payload SHALL be a JSON object with exactly five roots: `zotero.parent_item`, `zotero.attachment`, `chunk`, `index` and `links`.

#### Scenario: Root members
- **WHEN** a payload is composed
- **THEN** `zotero.parent_item` holds the allowlisted parent fields
- **AND** `zotero.attachment` holds `key`, `title`, `filename`, `content_type`, `md5`, `mtime` and `version`
- **AND** `chunk` holds `text`, `heading_path` (array), `pages` (1-based array), `block_types` (array), `boxes` (array of `{page, bbox}`), `ordinal`, `count` and `producer_version`, plus `images` (result-ZIP image entry names referenced by the chunk's blocks) omitted when empty and `bibliography` omitted when false
- **AND** `index` holds `fingerprint`, `parent_hash` (SHA-256 hex of the canonical, key-sorted JSON of the projected `zotero.parent_item` together with `links.item` and `links.pdf`; page links are per point and not hashed), `level`, `chunker_version` (chunk points), `payload_version`, `indexed_at` (RFC 3339), `usage` and, on attachment points, `space` (SHA-256 hex of the index's attachment-level dense vectors with their endpoints' identity and `document_prefix`)
- **AND** `links` holds the Zotero desktop links of the point

#### Scenario: Payload snapshot
- **WHEN** a fixture document is materialized
- **THEN** its payloads match a reviewed `insta` snapshot

### Requirement: Parent fields SHALL come from a constant allowlist
The parent projection SHALL copy native Zotero field names from item `data` JSON through a constant allowlist in code (`key`, `version`, `itemType`, `title`, `abstractNote`, `date`, `publicationTitle`, a preprint's `repository` and `archiveID`, `DOI`, `citationKey`, `url`, `extra` and the other curated bibliographic fields) and add the derived fields `year`, `creators`, `tags` and `collections`. Empty values SHALL be omitted. There SHALL be no catalog snapshot, overlay or generated projection code.

#### Scenario: Derived fields
- **WHEN** a parent item is projected
- **THEN** `year` is an integer parsed from `date` when present
- **AND** `creators` is an array of display strings `"Last, First"` or the single `name`
- **AND** `tags` is an array of tag strings and `collections` an array of collection keys

#### Scenario: Unknown field in Zotero response
- **WHEN** Zotero returns a field not in the allowlist
- **THEN** it is not copied into the payload

#### Scenario: Year derivation
- **WHEN** `date` is `"March 2019"`
- **THEN** `year` is `2019`

#### Scenario: Preprint venue
- **WHEN** a `preprint` item has `repository` `arXiv` and `archiveID` `arXiv:2212.07350`
- **THEN** both are in `zotero.parent_item`

#### Scenario: State tags
- **WHEN** an item carries `laboro-indexed:main` and `transformers`
- **THEN** its payload `tags` is `["transformers"]`

### Requirement: Payload indexes SHALL be declared once
The collection SHALL have payload indexes for the following fields:

| Index type | Fields |
|---|---|
| Keyword | `zotero.parent_item.key`, `zotero.parent_item.itemType`, `zotero.parent_item.tags`, `zotero.parent_item.collections`, `zotero.attachment.key`, `index.fingerprint` |
| Integer | `zotero.parent_item.year` |
| Full-text | `zotero.parent_item.creators` |
| Boolean | `chunk.bibliography` |

These declarations SHALL live in one constant list used by `ensure_collection`.

#### Scenario: Filter on tag
- **WHEN** a search filters on a tag
- **THEN** Qdrant evaluates it through the keyword index on `zotero.parent_item.tags`

### Requirement: Block types SHALL follow an element policy
Block types in `[chunking].drop` SHALL be discarded (default `header`, `footer`, `page_number`, `aside_text`, `index`). `page_footnote` blocks SHALL join the most recent text unit of their page. A text block with `continues_prev`, or starting lowercase after a paragraph without terminal punctuation or colon, SHALL join that paragraph. A block mostly inside an `image` or `chart` box of its page SHALL be discarded. Captions and footnotes SHALL be part of their unit. Unknown types SHALL be text.

#### Scenario: Running header and page number
- **WHEN** a page contains a `header` "6.5 BERNOULLI NUMBERS" and a `page_number` "287"
- **THEN** neither text appears in any chunk

#### Scenario: Paragraph across pages
- **WHEN** page 2 ends with "…the estimator is" and page 3 starts with a `continues_prev` block "unbiased."
- **THEN** one chunk contains "the estimator is unbiased." with pages `[2, 3]`

#### Scenario: Unmarked sentence broken by a figure
- **WHEN** a paragraph ends "…block and thread sizes", a figure follows, and then a text block "must be determined…" without `continues_prev`
- **THEN** one chunk contains "block and thread sizes must be determined…" and the figure's chunk follows it

#### Scenario: Text drawn in a figure
- **WHEN** a text block "(a)" lies inside the box of an `image` block of its page
- **THEN** "(a)" appears in no chunk

#### Scenario: Footnotes dropped by configuration
- **WHEN** `drop` contains `page_footnote`
- **THEN** footnote text appears in no chunk

#### Scenario: Bibliography dropped by configuration
- **WHEN** `[chunking].bibliography = "drop"`
- **THEN** `ref_text` blocks and sections under a bibliography heading produce no chunks

### Requirement: Equations SHALL stay with their context
A display equation SHALL form one atomic group with its introducing text and its continuation, and consecutive equations SHALL join one group. Equation LaTeX SHALL be kept verbatim inside `$$` delimiters. An equation without LaTeX SHALL appear as `[equation]` and keep its image. A text block that is only an equation number, right after an untagged equation, SHALL become that equation's `\tag`.

#### Scenario: Equation with a where-clause
- **WHEN** "The estimator is defined as" is followed by an equation and then "where n is the sample size."
- **THEN** one chunk contains all three in order, and no chunk boundary falls between them

#### Scenario: Introducing text ends a sentence
- **WHEN** the preceding paragraph ends with a full stop
- **THEN** only its last sentence joins the equation group and the rest of the paragraph may be packed separately

#### Scenario: Lead-in after another equation
- **WHEN** an equation is followed by "where S is the sample. Fourier transform of Eq 3 reveals:" and another equation
- **THEN** "Fourier transform of Eq 3 reveals:" starts the second equation's group and the where-sentence stays with the first

#### Scenario: Continuation detection
- **WHEN** the text after an equation starts with a lowercase letter or with `where`, `with`, `here`, `in which`, `for`, `and` or `such that`
- **THEN** it joins the equation group; otherwise it does not

#### Scenario: Equation number as text
- **WHEN** an untagged equation is followed by a text block "(13a)" and the equation `\tag{13b}`
- **THEN** the first equation's LaTeX ends with `\tag{13a}` and both form one run labelled `13a` and `13b`

#### Scenario: Image-only equation
- **WHEN** an equation block has empty content and an `image_source`
- **THEN** the chunk text contains `[equation]` and `chunk.images` contains the image

### Requirement: Statements, lists, tables, figures and code SHALL be atomic units
Theorem-like statements (with their following text and equations) SHALL be units, and a proof SHALL join its statement when both fit `max_chars`. Lists and code SHALL be single units. Tables and figures SHALL be floats: they never share a chunk with other units and never split the text around them.

#### Scenario: Statement labels
- **WHEN** a text block begins with Theorem, Lemma, Proposition, Corollary, Definition, Remark, Example, Conjecture, Claim, Assumption, Axiom or Proof
- **THEN** it starts a statement unit that continues until the next statement or heading, or through a block ending with ∎, □ or `Q.E.D.`

#### Scenario: Theorem and proof
- **WHEN** "Theorem 2. …" is followed by "Proof. …" and both fit `max_chars`
- **THEN** they are one chunk

#### Scenario: Long proof
- **WHEN** a statement exceeds `max_chars`
- **THEN** it is split at paragraph boundaries and each piece starts with the label line, such as `Theorem 2.`

#### Scenario: HTML table with spans
- **WHEN** a table's content is HTML with `rowspan` or `colspan`
- **THEN** its chunk text is the caption followed by a Markdown pipe table in which a spanned cell's text stands once, in the first cell it covers

#### Scenario: Group row over the column header
- **WHEN** a table's first row holds `Variance` spanning five columns and its second row the column names `AEE`, `3PE`, …
- **THEN** the Markdown header is the row of column names and the group row follows it as the first body row

#### Scenario: Oversized table
- **WHEN** a table exceeds `max_chars`
- **THEN** it is split by row groups and every piece repeats the caption and header row

#### Scenario: Float inside a paragraph
- **WHEN** a figure block lies between a paragraph and its `continues_prev` continuation
- **THEN** the paragraph is joined into one text chunk and the figure's chunk follows it

#### Scenario: Figure caption
- **WHEN** an `image` or `chart` block has captions
- **THEN** its captions and footnotes form a chunk of their own with the image in `chunk.images`

### Requirement: Cross-references SHALL be resolved within the document
In-text references to equations, figures and tables that exist in the same document SHALL be recorded in `chunk.references` as `{kind, label, page, text}`, at most 8 per chunk, skipping objects inside the chunk itself. The field SHALL be omitted when empty.

#### Scenario: Labels
- **WHEN** a document is chunked
- **THEN** equations are labelled by `\tag{N}`, and figures and tables by captions starting `Figure N`, `Fig. N` or `Table N` (case-insensitive)
- **AND** a reference's `text` is the equation LaTeX or the caption, truncated to 500 characters

#### Scenario: Equation reference
- **WHEN** a chunk says "substituting Eq. (3) gives" and equation `\tag{3}` is on another page
- **THEN** `chunk.references` contains `{kind: "equation", label: "3", page, text}` with that equation's LaTeX

#### Scenario: Lists and forms without a period
- **WHEN** a chunk says "Tables 1 and 2", "Figs. 3–5", "Fig 2" and "Eq 10", and the document has equations `\tag{10a}` and `\tag{10b}`
- **THEN** `chunk.references` names Tables 1 and 2, Figures 3, 4 and 5, Figure 2 and Equations 10a and 10b

#### Scenario: Unknown label
- **WHEN** a chunk mentions "Figure 9" and no caption starts with "Figure 9"
- **THEN** no reference is recorded

### Requirement: Points SHALL carry Zotero desktop links
`links` SHALL hold `item`, a `zotero://select` link to the parent item; `pdf`, a `zotero://open-pdf` link to the attachment; and `pages`, one `zotero://open-pdf` link with `?page=N` per entry of `chunk.pages`, in the same order. The library part SHALL be `library` for a user library and `groups/{library_id}` for a group library.

#### Scenario: User library
- **WHEN** a chunk of attachment `ATT12345` (parent `PAR12345`) spans pages 3 and 4 in a user library
- **THEN** `links.item` is `zotero://select/library/items/PAR12345`, `links.pdf` is `zotero://open-pdf/library/items/ATT12345`, and `links.pages` is `[".../ATT12345?page=3", ".../ATT12345?page=4"]`

#### Scenario: Group library
- **WHEN** the configured library is group 4711
- **THEN** the links use `zotero://select/groups/4711/items/…` and `zotero://open-pdf/groups/4711/items/…`

#### Scenario: Existing index
- **WHEN** sync runs on points written before links existed
- **THEN** their payloads are updated with links and nothing is re-embedded

### Requirement: Points SHALL record their level
Every point SHALL hold `index.level`, `chunk` or `document`, and `index.level` SHALL be a declared keyword payload index.

#### Scenario: Filtering by level
- **WHEN** a query is restricted to `index.level = "document"`
- **THEN** only document points are returned

### Requirement: Document points SHALL describe one item
An index with a document-level vector SHALL hold one document point per regular parent item in the sync scope that has a title, whether or not it has a PDF. Its payload SHALL have the roots `zotero.parent_item`, `index` and `links` (only `links.item`), and its embedded text SHALL be the vector's `fields` (default `title` and `abstractNote`), one `field: value` line each, leaving out fields without a value.

#### Scenario: Item without a PDF
- **WHEN** an item with a title and an abstract has no attachment
- **THEN** the index holds its document point and no chunk point

#### Scenario: Tags and creators
- **WHEN** a document vector's `fields = ["title", "tags", "creators"]`
- **THEN** the embedded text has the title, the tags comma-separated and the creator names

### Requirement: Points SHALL record the usage that produced them
`index.usage` SHALL hold, per dense vector of the point, `{tokens?, image_tokens?, cost?}`, and for an enriched chunk `enrichment: {TARGET: {input_tokens, output_tokens, cached_input_tokens?, cache_write_tokens?, cost?}}`, per target that enriched the chunk or its elements. A request's tokens SHALL be split over its inputs by character length; `cost` SHALL appear only when reported. Cache hits SHALL record the cached usage. Unknown usage SHALL be absent, not zero.

#### Scenario: Batch attribution
- **WHEN** one embedding request for three texts of 100, 100 and 200 characters reports 40 tokens
- **THEN** the three points record 10, 10 and 20 tokens for that vector

#### Scenario: Cache hit
- **WHEN** a point's vector comes from the embedding cache
- **THEN** its `index.usage` records the tokens stored with the cache entry

#### Scenario: Element descriptions
- **WHEN** a chunk's context note and the description of its one figure were generated
- **THEN** its `index.usage.enrichment` holds a `context` and a `figures` entry

### Requirement: Filter field paths SHALL be indexed
Every payload path of a filter field SHALL have a payload index of its field's type in the constant index list: besides the existing indexes, integer on `chunk.pages` and `element.page`, datetime on `zotero.parent_item.dateAdded`, and full-text on `zotero.parent_item.title`, `.publicationTitle`, `.proceedingsTitle`, `.bookTitle`, `.repository`, `chunk.heading_path` and `element.heading_path`. Missing indexes SHALL be created on existing collections without re-embedding.

#### Scenario: Existing collection
- **WHEN** `index sync` runs against a collection created before these indexes
- **THEN** the missing indexes are created and no attachment is re-embedded

### Requirement: Element points SHALL describe one equation run, figure or table
An index with an element-level vector SHALL hold one point per display-equation run, figure or table of each attachment that has text, next to the `zotero.*`, `index` and `links` roots. A run is a sequence of display equations in one chunk with no other block between them. Elements in bibliography chunks SHALL get no point.

#### Scenario: Equation point
- **WHEN** chunk 4 holds display equations (3) and (4) on page 2 with nothing between them
- **THEN** the index holds one equation point with labels `3` and `4`, their LaTeX one per line, page 2 and the `index.chunk_id` of chunk 4

#### Scenario: Captionless image
- **WHEN** a page holds an image block with no caption that no captioned figure follows
- **THEN** the index holds no figure point for it

### Requirement: The element root SHALL locate and describe its element
`element` SHALL hold `kind`, `labels` (numbers without parentheses, empty when unnumbered), `content` (LaTeX, caption or table text), `image` (the result-ZIP entry of a figure or table, when any), `page`, `bbox`, `heading_path`, `ordinal` and `description` (when enriched).

#### Scenario: Figure with panels
- **WHEN** two captionless image panels precede the block captioned "Figure 5"
- **THEN** one figure point holds labels `5`, the caption, the captioned block's image and the union of the three boxes

#### Scenario: Split table
- **WHEN** a long table is split across chunks 6 and 7
- **THEN** one table point holds it, with the `index.chunk_id` of chunk 6

### Requirement: Attachment points SHALL carry their chunk's ID
`index.chunk_id` SHALL be a chunk point's own ID and, on an element point, the ID of the first chunk that holds the element; document points SHALL have none. It SHALL have a keyword payload index in the one declared list. A chunk whose elements are described SHALL hold their descriptions in `chunk.element_descriptions`.

#### Scenario: Grouping key
- **WHEN** an equation of chunk 4 is indexed
- **THEN** its `index.chunk_id` equals the point ID of chunk 4, computed without a lookup

### Requirement: Front matter SHALL form its own section
When no heading precedes a document's first `doc_title`, the blocks before the first heading of the title's page, or before an `Abstract` or `Summary` heading after it on that page, and never past that page, SHALL be front matter: one section with an empty heading path in which `doc_title` and `paragraph_title` blocks are text. Front-matter chunks SHALL be embedded and get no `context` enrichment.

#### Scenario: Journal front page
- **WHEN** page 1 holds "RESEARCH ARTICLE", the title, the authors, a heading "OPEN ACCESS" with the citation box, then "Abstract" and "1 Introduction"
- **THEN** the front-matter chunks hold the label, the title, the authors, "OPEN ACCESS" and the citation box, with an empty heading path, and the abstract's chunk has heading path `["Abstract"]`

#### Scenario: No heading on the title page
- **WHEN** page 1 holds the title and the authors and page 2 starts with body text
- **THEN** only page 1 is front matter

### Requirement: Figures and tables SHALL follow the paragraph that mentions them
A figure or table mentioned in exactly one paragraph of body text (not a caption, table or bibliography; a paragraph counts once) SHALL be placed right after that paragraph, and kept in its chunk when both fit `max_chars`; otherwise it SHALL start the next chunk. A split table SHALL attach its first piece. Equations, and elements mentioned in no or several paragraphs, SHALL stay where they stand.

#### Scenario: Table placed on another page
- **WHEN** Table 1 floats to page 5 under "3.3.3" and only one paragraph of "4.2" mentions it ("Tables 1 and 2 report the results")
- **THEN** Table 1 follows that paragraph in the same chunk, with the heading path of "4.2"

#### Scenario: Mentioned in two paragraphs
- **WHEN** Figure 5 is mentioned in paragraphs of sections 4.2 and 4.4
- **THEN** it stays where MinerU placed it

#### Scenario: Mention in another caption
- **WHEN** Table 2's caption says "Same notation as Table 1"
- **THEN** that mention does not count for Table 1

#### Scenario: Pair too large
- **WHEN** a 1,500-character paragraph is the only one mentioning a 2,500-character table and `max_chars` is 3,200
- **THEN** the table starts the chunk after the paragraph's

#### Scenario: Chunk size change
- **WHEN** `target_chars` changes from 1,600 to 2,400
- **THEN** every figure and table stands after the same paragraph as before

### Requirement: Enrichment SHALL be optional and cached by model and input
When `[enrichment]` is configured, sync SHALL generate text for each configured target (`context`, `equations`, `tables`, `figures`) through the chat endpoint, store the joined result in `chunk.enrichment`, and cache every output on disk. Without `[enrichment]` no requests SHALL be made and `chunk.enrichment` SHALL be omitted.

#### Scenario: Cache key
- **WHEN** an output is generated
- **THEN** it is stored at `<cache_dir>/enrichment/<sha256>.json`, keyed by the model's `cache_as` name (else its ID), reasoning effort, prompt version, target, input text and context window

#### Scenario: Re-sync after a fingerprint change
- **WHEN** an attachment is re-indexed with unchanged chunks and enrichment settings
- **THEN** every enrichment output is read from the cache and no chat request is sent

#### Scenario: Chat endpoint fails
- **WHEN** a chat request fails or times out
- **THEN** the attachment fails, its existing points are unchanged and other attachments continue

#### Scenario: Another name of the same model
- **WHEN** `[models.fast].model` changes from `{ id = "m", cache_as = "m" }` to `{ id = "m:flex", cache_as = "m" }`, or the model's `base_url` changes
- **THEN** no cached output is requested again and no attachment is re-indexed
