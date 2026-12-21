## MODIFIED Requirements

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

### Requirement: Parent fields SHALL come from a constant allowlist
The parent projection SHALL copy native Zotero field names from item `data` JSON through a constant allowlist in code (`key`, `version`, `itemType`, `title`, `abstractNote`, `date`, `publicationTitle`, a preprint's `repository` and `archiveID`, `DOI`, `url`, `extra` and the other curated bibliographic fields) and add the derived fields `year`, `creators`, `tags` and `collections`. Empty values SHALL be omitted. There SHALL be no catalog snapshot, overlay or generated projection code.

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


### Requirement: Filter field paths SHALL be indexed
Every payload path of a filter field SHALL have a payload index of its field's type in the constant index list: besides the existing indexes, integer on `chunk.pages` and `element.page`, datetime on `zotero.parent_item.dateAdded`, and full-text on `zotero.parent_item.title`, `.publicationTitle`, `.proceedingsTitle`, `.bookTitle`, `.repository`, `chunk.heading_path` and `element.heading_path`. Missing indexes SHALL be created on existing collections without re-embedding.

#### Scenario: Existing collection
- **WHEN** `index sync` runs against a collection created before these indexes
- **THEN** the missing indexes are created and no attachment is re-embedded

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

## ADDED Requirements

### Requirement: Figures and tables SHALL belong to the chunk that mentions them
A figure or table mentioned in the prose of exactly one chunk (not in a bibliography, caption or table) SHALL be held by that chunk: its point's `index.chunk_id` and `element.heading_path`, and that chunk's `element_descriptions`. The chunk it stood in SHALL keep its text and follow that chunk, under its heading path. Equations, and elements mentioned in no or several chunks, SHALL stay where they stand.

#### Scenario: Table placed on another page
- **WHEN** Table 1 floats to page 5 under "3.3.3" and only a chunk of "4.2" mentions it ("Tables 1 and 2 report the results")
- **THEN** Table 1's element point carries that chunk's ID and heading path, and the table's chunk follows that chunk with the heading path of "4.2"

#### Scenario: Mentioned in two chunks
- **WHEN** Figure 5 is mentioned in chunks of sections 4.2 and 4.4
- **THEN** its element point keeps the chunk of its caption

#### Scenario: Mention in another caption
- **WHEN** Table 2's caption says "Same notation as Table 1"
- **THEN** that mention does not count for Table 1
