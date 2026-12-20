## MODIFIED Requirements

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
