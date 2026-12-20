## MODIFIED Requirements

### Requirement: Eval SHALL measure retrieval for a query file
`laboro index eval --queries FILE` SHALL run each query through one or more retrieval profiles (`--profile`, repeatable, or `--all-profiles`; default `[retrieval].default`) with `--limit` (default 20). Per profile it SHALL report each query's first matching rank, recall at 1, 5, 10 and 20, MRR, nDCG@10, recall@10 per `kind`, mean and p95 latency, and its spend, side by side as a table or with `--json` as `{profile: report}`. Eval SHALL take no lock and write nothing but its usage log lines.

#### Scenario: Query file
- **WHEN** the file is read
- **THEN** each answerable `[[query]]` has `text` and one or more relevant passages, inline or as `[[query.relevant]]`, each with one of `item_key` or `attachment_key`, `pages` (1-based), and optionally `contains` and `grade`; a query optionally has `kind`, `element` and `split`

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

### Requirement: Remote requests SHALL share per-service limits
Enrichment chat requests and embedding requests from all attachments SHALL share limits of `[models.NAME].concurrency` requests in flight per chat model and `[embeddings.NAME].concurrency` per embedding endpoint. Retries SHALL count against the same limit.

#### Scenario: Many small attachments
- **WHEN** twenty attachments are ready to embed and `[embeddings.qwen3].concurrency = 4`
- **THEN** at most four embedding requests are in flight at any time

## ADDED Requirements

### Requirement: Eval SHALL grade passages, check elements and split queries
A relevant passage SHALL have `grade` 1–3 (default 1); nDCG@10 SHALL credit each passage once, at its first hit, with its grade. A query's `element` (such as `equation 3`) SHALL be reported as the share of such queries with a relevant hit in the first 10 showing it. `split` SHALL be `dev` (default) or `test`; `--split dev|test|all` (default `dev`) SHALL select the queries run.

#### Scenario: Graded passages
- **WHEN** a query has passages of grades 3 and 1 and the grade-1 passage is the first hit
- **THEN** the query's rank is 1 and its nDCG@10 is below 1

#### Scenario: Test split
- **WHEN** eval runs with `--split test`
- **THEN** only queries with `split = "test"` run, keeping their positions in the file

### Requirement: Enrichment SHALL describe each element once per target
Sync SHALL send each chunk to the `context` target's model and each equation run, figure and table outside bibliography chunks to its kind's target model, with a built-in, versioned prompt per kind; a `vision = true` model SHALL get a figure's image crop from the result ZIP as an `image_url` data URL. Answers SHALL be cached by target, model, prompt version, window and input (with image bytes). The fingerprint SHALL cover each enabled target's model, prompt version, window and image input.

#### Scenario: Model change of one target
- **WHEN** `[enrichment.figures]` moves to another model
- **THEN** only figure descriptions are requested again; context, equation and table descriptions come from the cache

#### Scenario: Figure image
- **WHEN** a figure with an image is enriched by a vision model
- **THEN** the request carries the image as a `data:image/...;base64,` URL

#### Scenario: One description, two uses
- **WHEN** an equation of chunk 4 is described
- **THEN** the equation point embeds it as its `description` part and chunk 4's vectors with `element_descriptions` embed it as a context line
