## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL describe how the tools relate, not repeat their descriptions: the reading flow (search, get items, outline, section, cite with the page link), the filter field names and that filters take collection keys, the write workflow for papers with identifiers (look up with `add`, then move a standalone PDF under the new item), that writes happen only when asked, every retrieval profile as `name: description` with the default marked and, for a profile that cannot run, why; without semantic search, why it cannot run.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, `zotero_read_document`, `zotero_lookup_identifier` and each configured profile
- **AND** the capabilities include resources

#### Scenario: A profile's key is missing
- **WHEN** the server starts without the API key variable of a profile's reranker
- **THEN** that profile's line in the instructions names the variable

### Requirement: The outline SHALL disclose structure and sizes
`laboro://attachments/{key}/sections` SHALL return Markdown without body text: the sizes of `document` and of Zotero's `fulltext` when present, the page count and counts, then the heading tree. Each entry SHALL show its position, printed heading, page range, size in ≈ tokens, own size when it has subsections, and the number of images, tables and equations; those are counted, not sized.

#### Scenario: Outline of a paper
- **WHEN** the outline of an extraction with headings `1 Introduction`, `2 Methods`, `2.1 Data` is read
- **THEN** it lists positions `1`, `2` and `2.1` with those headings, their pages and sizes, and text before the first heading as `0`

## ADDED Requirements

### Requirement: The figures resource SHALL list figures and tables
`laboro://attachments/{key}/figures` SHALL return Markdown listing every figure, chart and table of the cached extraction in document order: its kind, page, caption and, when it has one, its image URI; no body text and no table rows.

#### Scenario: Figures of a paper
- **WHEN** the figures of an extraction with two figures and one table are read
- **THEN** the result has three entries with their pages and captions, and the figures' image URIs
