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

## ADDED Requirements

### Requirement: Front matter SHALL form its own section
When no heading precedes a document's first `doc_title`, the blocks before the first heading of the title's page, or before an `Abstract` or `Summary` heading after it on that page, and never past that page, SHALL be front matter: one section with an empty heading path in which `doc_title` and `paragraph_title` blocks are text. Front-matter chunks SHALL be embedded and get no `context` enrichment.

#### Scenario: Journal front page
- **WHEN** page 1 holds "RESEARCH ARTICLE", the title, the authors, a heading "OPEN ACCESS" with the citation box, then "Abstract" and "1 Introduction"
- **THEN** the front-matter chunks hold the label, the title, the authors, "OPEN ACCESS" and the citation box, with an empty heading path, and the abstract's chunk has heading path `["Abstract"]`

#### Scenario: No heading on the title page
- **WHEN** page 1 holds the title and the authors and page 2 starts with body text
- **THEN** only page 1 is front matter
