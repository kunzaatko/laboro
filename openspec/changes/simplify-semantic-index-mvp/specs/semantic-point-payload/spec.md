## ADDED Requirements

### Requirement: Chunks SHALL follow document structure
The chunker SHALL process blocks in page and reading order and maintain a heading path from `doc_title` and `paragraph_title` blocks by `level`. It SHALL:
- start a new chunk at each heading;
- pack consecutive content blocks up to a soft limit of about 1,800 characters;
- never exceed a hard limit of 3,000 characters, splitting oversized blocks at sentence boundaries, then at whitespace;
- keep a table, equation or code block whole when it fits the hard limit;
- append captions and footnotes to their block's text.

Chunks SHALL be deterministic for identical input and chunker version.

#### Scenario: Heading boundaries
- **WHEN** a section "2 Methods" is followed by two paragraphs and "3 Results"
- **THEN** the paragraphs form chunks with heading path `["2 Methods"]` and no chunk mixes text from both sections

#### Scenario: Very long paragraph
- **WHEN** one paragraph has 7,000 characters
- **THEN** it is split into chunks each at most 3,000 characters long, at sentence boundaries where possible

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
Each point payload SHALL be a JSON object with exactly four roots:

- `zotero.parent_item`: the allowlisted parent fields.
- `zotero.attachment`: `key`, `title`, `filename`, `content_type`, `md5`, `mtime`, `version`.
- `chunk`: `text`, `heading_path` (array), `pages` (1-based array), `block_types` (array), `boxes` (array of `{page, bbox}`), `images` (array of result-ZIP image entry names referenced by the chunk's blocks; omitted when empty), `ordinal`, `count`, `producer_version`.
- `index`: `fingerprint`, `parent_hash` (SHA-256 hex of the canonical, key-sorted JSON of the projected `zotero.parent_item`), `chunker_version`, `payload_version`, `embedding_model`, `indexed_at` (RFC 3339).

#### Scenario: Payload snapshot
- **WHEN** a fixture document is materialized
- **THEN** its payloads match a reviewed `insta` snapshot

### Requirement: Parent fields SHALL come from a constant allowlist
The parent projection SHALL copy native Zotero field names from item `data` JSON through a constant allowlist in code. The allowlist SHALL include `key`, `version`, `itemType`, `title`, `abstractNote`, `date`, `publicationTitle`, `bookTitle`, `proceedingsTitle`, `publisher`, `volume`, `issue`, `pages`, `DOI`, `ISBN`, `ISSN`, `url`, `language`, `extra`, and the other bibliographic fields already curated. It SHALL add the following derived fields:
- `year`: an integer parsed from `date` when present.
- `creators`: an array of display strings `"Last, First"` or the single `name`.
- `tags`: an array of tag strings.
- `collections`: an array of collection keys.

Empty values SHALL be omitted. There SHALL be no catalog snapshot, overlay or generated projection code.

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

These declarations SHALL live in one constant list used by `ensure_collection`.

#### Scenario: Filter on tag
- **WHEN** a search filters on a tag
- **THEN** Qdrant evaluates it through the keyword index on `zotero.parent_item.tags`
