## MODIFIED Requirements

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
- **WHEN** a `doc_title` block is encountered
- **THEN** the heading stack is reset and the title is not part of any heading path

#### Scenario: Very long paragraph
- **WHEN** one paragraph has 7,000 characters
- **THEN** it is split into chunks each at most `max_chars` long, at sentence boundaries where possible

#### Scenario: Short section remainder
- **WHEN** the last chunk of a section is shorter than `min_chars` (default 300) and fits into the previous chunk of the same section within `max_chars`
- **THEN** it is merged into that chunk

### Requirement: Embedded text SHALL carry context
The text sent to the embedding endpoint SHALL be the parts listed in `[embedding].embed_parts` in fixed order (title, headings, enrichment, references), each on its own line when non-empty, then a blank line and the chunk text. `[embedding].document_prefix` SHALL be prepended to the result. The stored `chunk.text` SHALL be the chunk text alone.

#### Scenario: No headings
- **WHEN** a document has no headings and no enrichment
- **THEN** the embedded text is the title, a blank line, and the chunk text

#### Scenario: Body only
- **WHEN** `embed_parts = []`
- **THEN** the embedded text is the chunk text alone

#### Scenario: Default parts
- **WHEN** `embed_parts` is not configured and a chunk has heading path `["2 Methods", "2.1 Data"]`
- **THEN** the embedded text is the title, `2 Methods > 2.1 Data`, a blank line, and the chunk text

#### Scenario: References embedded
- **WHEN** `embed_parts` contains `references` and the chunk refers to equation 3
- **THEN** the embedded text contains a line `Equation (3): ` followed by its LaTeX before the blank line

## ADDED Requirements

### Requirement: Block types SHALL follow an element policy
Block types listed in `[chunking].drop` SHALL be discarded. The default list is `header`, `footer`, `page_number`, `aside_text` and `index`. `page_footnote` blocks SHALL be appended to the most recent text unit on the same page. A text block with `continues_prev` SHALL be joined to the preceding text block. Captions and footnotes of tables, figures and code SHALL be part of their unit. Unknown block types SHALL be treated as text.

#### Scenario: Running header and page number
- **WHEN** a page contains a `header` "6.5 BERNOULLI NUMBERS" and a `page_number` "287"
- **THEN** neither text appears in any chunk

#### Scenario: Paragraph across pages
- **WHEN** page 2 ends with "…the estimator is" and page 3 starts with a `continues_prev` block "unbiased."
- **THEN** one chunk contains "the estimator is unbiased." with pages `[2, 3]`

#### Scenario: Footnotes dropped by configuration
- **WHEN** `drop` contains `page_footnote`
- **THEN** footnote text appears in no chunk

#### Scenario: Bibliography dropped by configuration
- **WHEN** `[chunking].bibliography = "drop"`
- **THEN** `ref_text` blocks and sections under a bibliography heading produce no chunks

### Requirement: Equations SHALL stay with their context
A display equation SHALL form one atomic group with its introducing text and its continuation, and consecutive equations SHALL join one group. Equation LaTeX SHALL be kept verbatim inside `$$` delimiters. An equation without LaTeX SHALL appear as `[equation]` and keep its image.

#### Scenario: Equation with a where-clause
- **WHEN** "The estimator is defined as" is followed by an equation and then "where n is the sample size."
- **THEN** one chunk contains all three in order, and no chunk boundary falls between them

#### Scenario: Introducing text ends a sentence
- **WHEN** the preceding paragraph ends with a full stop
- **THEN** only its last sentence joins the equation group and the rest of the paragraph may be packed separately

#### Scenario: Continuation detection
- **WHEN** the text after an equation starts with a lowercase letter or with `where`, `with`, `here`, `in which`, `for`, `and` or `such that`
- **THEN** it joins the equation group; otherwise it does not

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
- **THEN** its chunk text is the caption followed by a Markdown pipe table in which spanned cells repeat their text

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

#### Scenario: Unknown label
- **WHEN** a chunk mentions "Figure 9" and no caption starts with "Figure 9"
- **THEN** no reference is recorded

### Requirement: Enrichment SHALL be optional and cached
When `[enrichment]` is configured, sync SHALL generate text for each configured target (`context`, `equations`, `tables`, `figures`) through the chat endpoint, store the joined result in `chunk.enrichment`, and cache every output on disk. Without `[enrichment]` no requests SHALL be made and `chunk.enrichment` SHALL be omitted.

#### Scenario: Cache key
- **WHEN** an output is generated
- **THEN** it is stored at `<cache_dir>/enrichment/<sha256>.json`, keyed by base URL, model, prompt version, target, input text and context window

#### Scenario: Re-sync after a fingerprint change
- **WHEN** an attachment is re-indexed with unchanged chunks and enrichment settings
- **THEN** every enrichment output is read from the cache and no chat request is sent

#### Scenario: Chat endpoint fails
- **WHEN** a chat request fails or times out
- **THEN** the attachment fails, its existing points are unchanged and other attachments continue

