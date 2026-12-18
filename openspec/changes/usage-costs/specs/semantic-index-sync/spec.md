## MODIFIED Requirements

### Requirement: The CLI SHALL search with a profile
`laboro index search QUERY` SHALL run a retrieval profile (`--profile`, default `[retrieval].default`) with `--limit` (default 10) and print the hits (rank, score, item, pages, links and a text excerpt) and the search's spend, or with `--json` an object with `hits` (as `zotero_semantic_search` returns them) and `usage`. It SHALL take no lock and write nothing but its usage log line.

#### Scenario: Inspecting a profile
- **WHEN** `laboro index search "loss function" --profile notation` runs
- **THEN** the hits of the `notation` profile are printed

### Requirement: Eval SHALL measure retrieval for a query file
`laboro index eval --queries FILE` SHALL run each query through one or more retrieval profiles (`--profile`, repeatable, or `--all-profiles`; default `[retrieval].default`) with `--limit` (default 20). Per profile it SHALL report each query's first matching rank, recall at 1, 5, 10 and 20, MRR, nDCG@10, recall@10 per `kind`, mean and p95 latency, and its spend, side by side as a table or with `--json` as `{profile: report}`. Eval SHALL take no lock and write nothing but its usage log lines.

#### Scenario: Query file
- **WHEN** the file is read
- **THEN** each `[[query]]` has `text`, one of `item_key` or `attachment_key`, `pages` (1-based), and optionally `contains` and `kind`

#### Scenario: Matching hit
- **WHEN** a chunk hit has the expected item or attachment, its pages intersect `pages`, and its text contains `contains` (case-insensitive, whitespace-normalised) when given, or a document hit has the expected item (for a query naming an attachment, the parent item that the index records for it)
- **THEN** the hit matches, and the first matching hit's position is the query's rank

#### Scenario: Query not found
- **WHEN** no hit within the limit matches a query
- **THEN** that query has no rank, counts as a miss for every recall cutoff, and contributes 0 to MRR and nDCG

#### Scenario: Invalid query file
- **WHEN** a query has neither `item_key` nor `attachment_key`
- **THEN** eval fails before searching, naming the query index

#### Scenario: Comparing modes
- **WHEN** eval runs with `--profile hybrid --profile hybrid-rerank`
- **THEN** one report shows both profiles' metrics side by side for the same queries
