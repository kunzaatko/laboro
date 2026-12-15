## MODIFIED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract` (warm the MinerU cache only), `sync` (extract, chunk, enrich when configured, embed, and write points), `rebuild` (recreate the collection, then run an unscoped sync) and `eval` (measure retrieval against a query file). There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract` or `sync` is invoked
- **THEN** it accepts `--collection NAME` (the exact collection name), repeatable `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` also accepts `--force`

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

### Requirement: Each attachment SHALL have a content fingerprint
The fingerprint SHALL be SHA-256 over canonical JSON of:
- the attachment key;
- the Zotero `md5` and `mtime`;
- the MinerU `tier` and `ocr_mode`;
- the chunker version and the `[chunking]` options;
- the payload version;
- the embedding `base_url`, `model`, resolved `dimensions`, `document_prefix` and `embed_parts`;
- the enrichment `base_url`, `model`, `targets`, `window_chars` and prompt version, or null when enrichment is disabled.

Parent-item metadata SHALL NOT be part of the fingerprint.

#### Scenario: Embedding model changes
- **WHEN** `[embedding].model` changes
- **THEN** every attachment's fingerprint changes and the next sync re-embeds it, reusing cached MinerU results

#### Scenario: Chunking option changes
- **WHEN** `[chunking].target_chars` changes
- **THEN** every attachment's fingerprint changes and the next sync re-chunks it, reusing cached MinerU results

## ADDED Requirements

### Requirement: Empty extractions SHALL fail the attachment
An attachment whose parsed document yields no chunks SHALL be reported as failed, with a message naming the MinerU tier and `ocr_mode` and suggesting `ocr_mode = "auto"` for scanned PDFs. Its existing points SHALL be left unchanged.

#### Scenario: Scanned PDF parsed as text
- **WHEN** a scanned PDF is extracted with `ocr_mode = "txt"` and MinerU returns no text blocks
- **THEN** sync reports that attachment as failed and exits non-zero

### Requirement: Eval SHALL measure retrieval for a query file
`zotero-mcp index eval --queries FILE` SHALL run each query of a TOML file through the search used by `zotero_semantic_search` (`--limit`, default 20) and report each query's first matching rank, recall at 1, 5, 10 and 20, MRR, and recall@10 per `kind`, as a table or with `--json` as JSON. Eval SHALL take no lock and write nothing.

#### Scenario: Query file
- **WHEN** the file is read
- **THEN** each `[[query]]` has `text`, one of `item_key` or `attachment_key`, `pages` (1-based), and optionally `contains` and `kind`

#### Scenario: Matching hit
- **WHEN** a hit has the expected item or attachment, its pages intersect `pages`, and its text contains `contains` (case-insensitive, whitespace-normalised) when given
- **THEN** the hit matches, and the first matching hit's position is the query's rank

#### Scenario: Query not found
- **WHEN** no hit within the limit matches a query
- **THEN** that query has no rank, counts as a miss for every recall cutoff, and contributes 0 to MRR

#### Scenario: Invalid query file
- **WHEN** a query has neither `item_key` nor `attachment_key`
- **THEN** eval fails before searching, naming the query index
