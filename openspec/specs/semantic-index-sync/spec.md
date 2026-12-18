# semantic-index-sync Specification

## Purpose

Define the `laboro index` commands that turn the PDFs of a Zotero library into Qdrant points and keep them converged: targets and fingerprints, idempotent writes and guarded deletions, locking, dry runs, progress and status reports, and retrieval evaluation.

## Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract`, `sync`, `rebuild`, `eval` and `status`. `sync`, `rebuild` and `status` SHALL accept repeatable `--index NAME` to restrict them to configured indexes, all indexes by default. There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract` or `sync` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` also accepts `--force` and `--index`

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

#### Scenario: One index
- **WHEN** `index sync --all --index small` runs
- **THEN** only the `small` index is written

### Requirement: Targets SHALL be the PDF attachments in scope
The source SHALL list attachments with content type `application/pdf` in the selected scope, using local-first Zotero reads with Web fallback. Each attachment SHALL be listed with its parent item's `data` JSON. Standalone PDF attachments without a parent SHALL use the attachment itself as the parent. Attachments whose file is unavailable SHALL be reported as skipped.

#### Scenario: Collection selector
- **WHEN** `--collection "Thesis"` is given
- **THEN** the targets are the PDF attachments of items in that collection and its subcollections

### Requirement: Each attachment SHALL have a content fingerprint
Each index SHALL compute a fingerprint per attachment as SHA-256 over canonical JSON of the attachment key, Zotero `md5` and `mtime`, MinerU `tier` and `ocr_mode`, the chunker version and the index's effective chunking, the payload version, the enrichment settings (or null), and the definitions of the index's chunk-level vectors with their endpoints' `api`, `base_url`, `model`, configured `dimensions` and `document_prefix`. Parent-item metadata SHALL NOT be part of it.

#### Scenario: Embedding model changes
- **WHEN** the model of an endpoint used by index `main` changes
- **THEN** `main`'s fingerprints change and the next sync re-embeds it, while other indexes stay unchanged

#### Scenario: Chunking option changes
- **WHEN** `[chunking].target_chars` changes
- **THEN** every index without its own `target_chars` is re-chunked, reusing cached MinerU results

### Requirement: Sync SHALL converge by idempotent writes
For each target, `sync` SHALL compare the fingerprint and `index.parent_hash` stored for that attachment in the collection with the current ones and write only what differs. Failures SHALL be isolated per attachment, reported, and reflected in a non-zero exit status without stopping other attachments. A rerun after interruption SHALL converge without recovery steps.

#### Scenario: Fingerprint differs or no points exist
- **WHEN** the stored fingerprint differs from the current one, or no points exist
- **THEN** sync obtains the cached or fresh MinerU result, chunks it, embeds it, and upserts all points with `wait=true`
- **AND** it then deletes that attachment's points whose `index.fingerprint` differs from the new one

#### Scenario: Only parent metadata or stale points differ
- **WHEN** the current fingerprint is stored but the parent hash differs, or points with another fingerprint remain
- **THEN** sync (action `update-metadata`) deletes the stale-fingerprint points and overwrites the `zotero.parent_item` payload key and `index.parent_hash` on the attachment's points by filter, without embedding

#### Scenario: Nothing differs
- **WHEN** the stored fingerprint and parent hash equal the current ones and no other fingerprint is stored
- **THEN** sync does nothing for that attachment

#### Scenario: Interrupted after upsert
- **WHEN** the process dies after upserting new points but before deleting old ones
- **THEN** the next sync sees the new fingerprint, finds nothing to re-embed, and deletes the remaining stale points

#### Scenario: Parent title edited
- **WHEN** only the parent item's title changes in Zotero
- **THEN** sync updates the parent payload on that attachment's points and makes no MinerU or embedding request

### Requirement: Only unscoped sync SHALL delete absent attachments
`sync --all` SHALL delete points of attachments that are indexed in the collection but absent from the complete listing. It SHALL delete nothing when the listing is empty or when any parent's attachment listing failed. When the deletion set exceeds half of the indexed attachments and more than 10 attachments, it SHALL refuse to delete unless `--force` is given. Selector-scoped syncs SHALL NOT delete points outside the selected scope.

#### Scenario: Incomplete listing
- **WHEN** listing the attachments of any parent item fails during `sync --all`
- **THEN** no points are deleted and the run reports that deletion was skipped because the listing is incomplete

#### Scenario: Attachment trashed in Zotero
- **WHEN** an indexed PDF is deleted from Zotero and `sync --all` runs
- **THEN** its points are deleted

#### Scenario: Suspicious listing
- **WHEN** the local API returns only 3 of 200 indexed attachments
- **THEN** no points are deleted, the run reports the refused deletion count, and the exit status is non-zero

### Requirement: Collections SHALL be ensured idempotently
Before writing, sync SHALL ensure each index's collection: create it if absent with the index's named vectors (cosine dense vectors of their endpoint's dimension, sparse BM25 vectors with the IDF modifier) and the declared payload indexes; and fail with guidance to run `index rebuild --index NAME` if its vectors differ from the configuration. `index rebuild` SHALL recreate the selected collections and run an unscoped sync for them.

#### Scenario: Vector added to an index
- **WHEN** a vector is added to `[indexes.main].vectors` after its collection exists
- **THEN** sync fails before writing, naming the vector and suggesting `laboro index rebuild --index main`

#### Scenario: Dimension mismatch
- **WHEN** an endpoint now produces 1024-dimensional vectors and the collection has 768
- **THEN** sync fails before writing, suggesting a rebuild of that index

#### Scenario: Keyword index added to an existing collection
- **WHEN** a `bm25` vector is added to an index whose collection exists
- **THEN** sync fails before writing and suggests rebuilding that index, because Qdrant cannot add a vector to a collection

#### Scenario: Keyword settings changed
- **WHEN** a `bm25` vector's `stopwords` change
- **THEN** that index's fingerprints change and the next sync rewrites its points, reusing cached dense vectors

### Requirement: Dry run SHALL plan without side effects
`sync --dry-run` SHALL list each target with its action (`index`, `reindex`, `update-metadata`, `unchanged`, `skip`, `delete`) and print totals. To do so it reads only Zotero, the cache directory and the collection. It SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant, or take the lock. If the collection is absent, every target is planned as `index`.

#### Scenario: Dimensions not configured
- **WHEN** `[embedding].dimensions` is unset and the collection exists
- **THEN** the dry run reads the collection's `dense` vector size and uses it to compute fingerprints, so unchanged attachments are reported as `unchanged`

#### Scenario: Dry run with Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the dry run fails with a connection error naming the configured URL

### Requirement: Writing commands SHALL hold one advisory lock
Non-dry-run `extract`, non-dry-run `sync`, and `rebuild` SHALL hold a non-blocking exclusive OS file lock on `<cache_dir>/index.lock` for their duration. If the lock is already held, the command SHALL fail immediately with a message that another index command is running. The MCP server and dry runs SHALL NOT take the lock.

#### Scenario: Two syncs
- **WHEN** a second `index sync --all` starts while one is running
- **THEN** it exits non-zero without contacting any service

### Requirement: Progress SHALL be reported per attachment
Each processed attachment SHALL produce one result line on stderr with its action, parent title, attachment key, chunk count or error, and elapsed time, and the run SHALL end with a summary that counts actions and failures. When stderr is not a terminal, output SHALL be line-oriented without control sequences. Output SHALL NOT include secrets or the local paths of attachment files.

#### Scenario: Summary
- **WHEN** a sync finishes with 10 indexed, 2 unchanged and 1 failed
- **THEN** the summary shows those counts and the exit status is non-zero

#### Scenario: Output piped to a file
- **WHEN** `index sync --all 2> sync.log` runs
- **THEN** the log holds the header, one line per attachment and the summary, with no progress-bar redraws

### Requirement: Empty extractions SHALL fail the attachment
An attachment whose parsed document yields no chunks SHALL be reported as failed, with a message naming the MinerU tier and `ocr_mode` and suggesting `ocr_mode = "auto"` for scanned PDFs. Its existing points SHALL be left unchanged.

#### Scenario: Scanned PDF parsed as text
- **WHEN** a scanned PDF is extracted with `ocr_mode = "txt"` and MinerU returns no text blocks
- **THEN** sync reports that attachment as failed and exits non-zero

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

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL and collection, embedding model, MinerU URL and tier, and the concurrency of each remote service. When stderr is a terminal, `extract`, `sync` and `rebuild` SHALL show one progress bar per stage, each with the attachments it is working on, and an overall bar by pages with elapsed and estimated remaining time; `eval` SHALL show a bar over its queries.

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the extract, enrich, embed and write bars advance independently, and result lines scroll above them

### Requirement: Status SHALL be read-only
`index status` SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant or the cache, or take the lock. It SHALL accept the selectors of `sync`, default to `--all`, and print JSON on stdout with `--json`. An unreachable service SHALL be reported in its section without stopping the report, and the exit status SHALL then be non-zero.

#### Scenario: Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the Qdrant section names the configured URL and the error, the Zotero and cache sections are still reported, and the exit status is non-zero

### Requirement: Status SHALL report the index and its services
`index status` SHALL report the configuration in use as in the progress header plus the search mode; for Qdrant, the server version, whether the collection exists, its point count and vector size, and whether the `chunk.text` keyword index exists with the configured parameters; and for the MinerU result cache, the number of cached results and their total size.

#### Scenario: Collection absent
- **WHEN** the configured collection does not exist
- **THEN** status reports that the collection is absent and every attachment in scope as not indexed

### Requirement: Status SHALL report library coverage
Using the sync planner, `index status` SHALL count the PDF attachments in scope that are up to date, need re-indexing, need a metadata update, are not indexed, or would be skipped; with `--all`, the indexed attachments no longer in the library; and the share of the attachments in scope that are up to date, as a percentage.

#### Scenario: Partly indexed library
- **WHEN** 40 of 50 PDF attachments are indexed with current fingerprints, 3 have stale fingerprints and 7 have no points
- **THEN** status reports 40 up to date, 3 to re-index, 7 not indexed and 80% indexed

### Requirement: Extraction SHALL run ahead of the other stages
During `sync`, `rebuild` and `extract`, the attachments that need extraction SHALL be submitted to MinerU in plan order with up to `[mineru].concurrency` tasks in flight, independently of how fast later stages progress. Attachments whose result is cached, or has just been extracted, SHALL proceed to chunking, enrichment, embedding and writing while extraction continues.

#### Scenario: Slow enrichment
- **WHEN** enrichment of the first extracted attachment takes ten minutes
- **THEN** MinerU tasks for the following attachments keep being submitted during those ten minutes

### Requirement: Remote requests SHALL share per-service limits
Enrichment chat requests and embedding requests from all attachments SHALL share limits of `[enrichment].concurrency` and `[embedding].concurrency` requests in flight. Retries SHALL count against the same limit.

#### Scenario: Many small attachments
- **WHEN** twenty attachments are ready to embed and `[embedding].concurrency = 4`
- **THEN** at most four embedding requests are in flight at any time

### Requirement: Concurrent processing SHALL keep per-attachment guarantees
An attachment's points SHALL be written only after all its chunks are embedded, and its stale points SHALL be deleted only after its new points are written. A failure in any stage SHALL fail only that attachment and write nothing for it. Deletions of absent attachments SHALL run after every target has finished. Interrupting the command SHALL write nothing partial for unfinished attachments.

#### Scenario: One attachment fails while others continue
- **WHEN** the embedding of one attachment fails while three others are being enriched
- **THEN** the three others are written, the failed one keeps its previous points, and the exit status is non-zero

### Requirement: Progress SHALL be weighted by pages
The overall estimate SHALL count work in PDF pages: page counts are read from the PDFs before extraction, from the cached MinerU result for cached attachments, and estimated from the file size when neither is available until the real count is known. The extraction bar SHALL count pages, the enrichment bar requests, the embedding bar chunks and the write bar attachments.

#### Scenario: One long and many short papers
- **WHEN** a sync covers one 300-page thesis and ten 10-page papers and the ten papers are done
- **THEN** the overall bar shows about a quarter of the work done, not ten of eleven

### Requirement: Planning SHALL show its current step
`index status`, `sync`, `rebuild` and `extract` SHALL, on a terminal, show the step they are working on while they plan and collect state: connecting to Qdrant, listing the Zotero library, inspecting attachments with a count of inspected and total, reading the collection state, and scanning the caches. Zotero lookups during planning SHALL run concurrently with a fixed bound.

#### Scenario: Status of a large library
- **WHEN** `index status` runs in a terminal on a library of 2000 items
- **THEN** a spinner names the step and counts inspected attachments until the report prints

### Requirement: Document points SHALL have their own fingerprint
A document point's fingerprint SHALL be SHA-256 over the item key, the item's parent hash, the payload version and the definitions of the index's document-level vectors.

#### Scenario: Fields change
- **WHEN** a document vector's `fields` change
- **THEN** the next sync rewrites the document points and leaves every attachment unchanged

#### Scenario: Title edited
- **WHEN** an item's title changes in Zotero
- **THEN** its document point is rewritten and its chunk points get a metadata update without re-embedding

### Requirement: Sync SHALL feed every index from one extraction
Per attachment, sync SHALL extract once, chunk and enrich once per distinct effective chunking, and write each selected index from those chunks. A failure writing one index SHALL NOT prevent writing the others, and each index keeps the all-or-nothing guarantee per attachment.

#### Scenario: Two indexes, same chunking
- **WHEN** indexes `a` and `b` share chunking and enrichment is configured
- **THEN** each chunk is enriched once and both indexes receive it

### Requirement: Embeddings SHALL be cached by vector and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (`api`, `base_url`, `model`, `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`

### Requirement: The CLI SHALL search with a profile
`laboro index search QUERY` SHALL run a retrieval profile (`--profile`, default `[retrieval].default`) with `--limit` (default 10) and print the hits (rank, score, item, pages, links and a text excerpt) and the search's spend, or with `--json` an object with `hits` (as `zotero_semantic_search` returns them) and `usage`. It SHALL take no lock and write nothing but its usage log line.

#### Scenario: Inspecting a profile
- **WHEN** `laboro index search "loss function" --profile notation` runs
- **THEN** the hits of the `notation` profile are printed

### Requirement: Text output SHALL show numbers in readable units
The text output of every CLI command SHALL format numbers for reading: counts above 999 with a short-scale suffix rounded to one decimal below 100 of the unit (`1.3K`), byte sizes in IEC units (`19.5 MiB`), costs in US dollars with two decimals from $1 and two significant digits below, never in scientific notation (`$0.0016`), and percentages with at most one decimal. Values SHALL be rounded, not truncated. JSON output SHALL keep exact numbers.

#### Scenario: Token count
- **WHEN** a report shows 1,399 tokens
- **THEN** it reads `1.4K tokens`, and the JSON output holds `1399`

#### Scenario: Small cost
- **WHEN** a cost is 0.0000126 dollars
- **THEN** it reads `$0.000013`

### Requirement: Terminal output SHALL be styled
On a terminal, command output SHALL style section titles, labels and outcomes; without a terminal or with `NO_COLOR` set it SHALL be plain text with the same lines.

#### Scenario: Piped status
- **WHEN** `laboro index status | cat` runs
- **THEN** the output contains no escape sequences
