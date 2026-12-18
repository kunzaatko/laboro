## RENAMED Requirements

- FROM: `### Requirement: Payloads SHALL have four roots`
- TO: `### Requirement: Payloads SHALL have five roots`

## MODIFIED Requirements

### Requirement: Payloads SHALL have five roots
Each point payload SHALL be a JSON object with exactly five roots: `zotero.parent_item`, `zotero.attachment`, `chunk`, `index` and `links`.

#### Scenario: Root members
- **WHEN** a payload is composed
- **THEN** `zotero.parent_item` holds the allowlisted parent fields
- **AND** `zotero.attachment` holds `key`, `title`, `filename`, `content_type`, `md5`, `mtime` and `version`
- **AND** `chunk` holds `text`, `heading_path` (array), `pages` (1-based array), `block_types` (array), `boxes` (array of `{page, bbox}`), `ordinal`, `count` and `producer_version`, plus `images` (result-ZIP image entry names referenced by the chunk's blocks) omitted when empty and `bibliography` omitted when false
- **AND** `index` holds `fingerprint`, `parent_hash` (SHA-256 hex of the canonical, key-sorted JSON of the projected `zotero.parent_item` together with `links.item` and `links.pdf`; page links are per point and not hashed), `chunker_version`, `payload_version`, `embedding_model` and `indexed_at` (RFC 3339)
- **AND** `links` holds the Zotero desktop links of the point

#### Scenario: Payload snapshot
- **WHEN** a fixture document is materialized
- **THEN** its payloads match a reviewed `insta` snapshot

## ADDED Requirements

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
