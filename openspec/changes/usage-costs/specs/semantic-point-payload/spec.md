## MODIFIED Requirements

### Requirement: Payloads SHALL have five roots
Each point payload SHALL be a JSON object with exactly five roots: `zotero.parent_item`, `zotero.attachment`, `chunk`, `index` and `links`.

#### Scenario: Root members
- **WHEN** a payload is composed
- **THEN** `zotero.parent_item` holds the allowlisted parent fields
- **AND** `zotero.attachment` holds `key`, `title`, `filename`, `content_type`, `md5`, `mtime` and `version`
- **AND** `chunk` holds `text`, `heading_path` (array), `pages` (1-based array), `block_types` (array), `boxes` (array of `{page, bbox}`), `ordinal`, `count` and `producer_version`, plus `images` (result-ZIP image entry names referenced by the chunk's blocks) omitted when empty and `bibliography` omitted when false
- **AND** `index` holds `fingerprint`, `parent_hash` (SHA-256 hex of the canonical, key-sorted JSON of the projected `zotero.parent_item` together with `links.item` and `links.pdf`; page links are per point and not hashed), `level`, `chunker_version` (chunk points), `payload_version`, `indexed_at` (RFC 3339) and `usage`
- **AND** `links` holds the Zotero desktop links of the point

#### Scenario: Payload snapshot
- **WHEN** a fixture document is materialized
- **THEN** its payloads match a reviewed `insta` snapshot

## ADDED Requirements

### Requirement: Points SHALL record the usage that produced them
`index.usage` SHALL hold, per dense vector of the point, `{tokens, cost?}`, and for an enriched chunk `enrichment: {input_tokens, output_tokens, cost?}`. A request's reported tokens SHALL be split over its inputs in proportion to their character length so that the shares sum to the reported total; `cost` SHALL be present only when the provider reported one. Usage served from a cache SHALL be the cached usage. Unknown usage SHALL be absent, not zero.

#### Scenario: Batch attribution
- **WHEN** one embedding request for three texts of 100, 100 and 200 characters reports 40 tokens
- **THEN** the three points record 10, 10 and 20 tokens for that vector

#### Scenario: Cache hit
- **WHEN** a point's vector comes from the embedding cache
- **THEN** its `index.usage` records the tokens stored with the cache entry
