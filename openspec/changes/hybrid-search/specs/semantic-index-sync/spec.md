## MODIFIED Requirements

### Requirement: Collections SHALL be ensured idempotently
Before writing, the CLI SHALL ensure the collection:
- create it if absent, with the cosine vector `dense` of the embedding dimension;
- fail with guidance to run `index rebuild` if the `dense` size differs;
- create missing payload indexes;
- re-declare a text index whose parameters differ.

`index rebuild` SHALL delete and recreate the collection, then run `sync --all`.

#### Scenario: Dimension mismatch
- **WHEN** the configured model produces 1024-dimensional vectors and the collection has 768
- **THEN** sync fails before writing, suggesting `zotero-mcp index rebuild`

#### Scenario: Keyword index added to an existing collection
- **WHEN** a collection indexed before this change is synced
- **THEN** the BM25 index on `chunk.text` is created and no point is re-written

#### Scenario: Keyword settings changed
- **WHEN** `keyword_stopwords` changes, or the index was created without scoring
- **THEN** sync re-declares the `chunk.text` index with the new parameters, and attachments stay unchanged

### Requirement: Eval SHALL measure retrieval for a query file
`zotero-mcp index eval --queries FILE` SHALL run each query of a TOML file through the search used by `zotero_semantic_search`. It takes `--limit` (default 20) and `--mode` (default `[search].mode`). It SHALL report each query's first matching rank, recall at 1, 5, 10 and 20, MRR, and recall@10 per `kind`, together with the mode, as a table or with `--json` as JSON. Eval SHALL take no lock and write nothing.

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

#### Scenario: Comparing modes
- **WHEN** eval runs with `--mode keyword` and then `--mode hybrid` on one collection
- **THEN** both runs use the same collection and report their mode
