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

### Requirement: Filter field paths SHALL be indexed
Every payload path of a filter field SHALL have a payload index of its field's type in the constant index list: besides the existing indexes, integer on `chunk.pages` and `element.page`, datetime on `zotero.parent_item.dateAdded`, and full-text on `zotero.parent_item.title`, `.publicationTitle`, `.proceedingsTitle`, `.bookTitle`, `.repository`, `chunk.heading_path` and `element.heading_path`. Missing indexes SHALL be created on existing collections without re-embedding.

#### Scenario: Existing collection
- **WHEN** `index sync` runs against a collection created before these indexes
- **THEN** the missing indexes are created and no attachment is re-embedded
