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
