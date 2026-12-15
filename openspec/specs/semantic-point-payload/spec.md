# semantic-point-payload Specification

## Purpose

TBD - created by archiving change simplify-semantic-index-mvp. Update Purpose after archive.

## Requirements

### Requirement: Chunks SHALL follow document structure
The chunker SHALL process blocks in page and reading order and maintain a heading path from `doc_title` and `paragraph_title` blocks by `level`, starting a new chunk at each heading. Chunks SHALL be deterministic for identical input and chunker version.

#### Scenario: Size limits
- **WHEN** consecutive content blocks are packed
- **THEN** a chunk grows up to a soft limit of about 1,800 characters and never exceeds a hard limit of 3,000 characters
- **AND** oversized blocks are split at sentence boundaries, then at whitespace
- **AND** a table, equation or code block stays whole when it fits the hard limit
- **AND** captions and footnotes are appended to their block's text

#### Scenario: Heading boundaries
- **WHEN** a section "2 Methods" is followed by two paragraphs and "3 Results"
- **THEN** the paragraphs form chunks with heading path `["2 Methods"]` and no chunk mixes text from both sections

#### Scenario: Very long paragraph
- **WHEN** one paragraph has 7,000 characters
- **THEN** it is split into chunks each at most 3,000 characters long, at sentence boundaries where possible

### Requirement: Bibliography chunks SHALL be marked
A chunk SHALL be marked `chunk.bibliography: true` when it contains a block of type `ref_text` or when its nearest heading (the last `heading_path` element) is a bibliography title. The marker SHALL be omitted when false.

#### Scenario: Bibliography heading
- **WHEN** the nearest heading is `7. References`, `VII. REFERENCES`, `Bibliography`, `Literature Cited`, `Works Cited`, `Literatur` or `Références`, compared case-insensitively and ignoring leading numbering
- **THEN** the chunk has `chunk.bibliography: true`

#### Scenario: Reference block
- **WHEN** a chunk contains a `ref_text` block
- **THEN** the chunk has `chunk.bibliography: true`

### Requirement: Embedded text SHALL carry context
The text sent to the embedding endpoint SHALL be the parent item title, a newline, the heading path joined by ` > `, a blank line, and then the chunk text. Empty parts SHALL be omitted. The configured `[embedding].document_prefix` SHALL be prepended to that text before embedding. The stored `chunk.text` SHALL be the chunk text alone.

#### Scenario: No headings
- **WHEN** a document has no headings
- **THEN** the embedded text is the title, a blank line, and the chunk text

### Requirement: Point IDs SHALL be deterministic UUIDv5
Each point ID SHALL be UUIDv5 in a fixed application namespace over `"{library_type}:{library_id}:{attachment_key}:{fingerprint}:{ordinal}"`, where `ordinal` is the 0-based chunk index.

#### Scenario: Rerun
- **WHEN** the same attachment with the same fingerprint is indexed twice
- **THEN** the same point IDs are written

### Requirement: Payloads SHALL have four roots
Each point payload SHALL be a JSON object with exactly four roots: `zotero.parent_item`, `zotero.attachment`, `chunk` and `index`.

#### Scenario: Root members
- **WHEN** a payload is composed
- **THEN** `zotero.parent_item` holds the allowlisted parent fields
- **AND** `zotero.attachment` holds `key`, `title`, `filename`, `content_type`, `md5`, `mtime` and `version`
- **AND** `chunk` holds `text`, `heading_path` (array), `pages` (1-based array), `block_types` (array), `boxes` (array of `{page, bbox}`), `ordinal`, `count` and `producer_version`, plus `images` (result-ZIP image entry names referenced by the chunk's blocks) omitted when empty and `bibliography` omitted when false
- **AND** `index` holds `fingerprint`, `parent_hash` (SHA-256 hex of the canonical, key-sorted JSON of the projected `zotero.parent_item`), `chunker_version`, `payload_version`, `embedding_model` and `indexed_at` (RFC 3339)

#### Scenario: Payload snapshot
- **WHEN** a fixture document is materialized
- **THEN** its payloads match a reviewed `insta` snapshot

### Requirement: Parent fields SHALL come from a constant allowlist
The parent projection SHALL copy native Zotero field names from item `data` JSON through a constant allowlist in code (`key`, `version`, `itemType`, `title`, `abstractNote`, `date`, `publicationTitle`, `DOI`, `url`, `extra` and the other curated bibliographic fields) and add the derived fields `year`, `creators`, `tags` and `collections`. Empty values SHALL be omitted. There SHALL be no catalog snapshot, overlay or generated projection code.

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
