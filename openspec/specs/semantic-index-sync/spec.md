# semantic-index-sync Specification

## Purpose

Define the `laboro index` commands that turn the PDFs of a Zotero library into Qdrant points and keep them converged: targets and fingerprints, idempotent writes and guarded deletions, locking, dry runs, progress and status reports, and retrieval evaluation.

## Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract`, `sync`, `rebuild`, `eval` and `status`. `sync`, `rebuild` and `status` SHALL accept repeatable `--index NAME` to restrict them to configured indexes, all indexes by default. `rebuild` SHALL accept the selectors of `sync` and require at least one. There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract`, `sync` or `rebuild` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` and `rebuild` also accept `--force` and `--index`
- **AND** `sync` also accepts `--update`

#### Scenario: No selector
- **WHEN** `index sync` or `index rebuild` runs without selectors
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
Each index SHALL compute a fingerprint per attachment as SHA-256 over canonical JSON of the attachment key, Zotero `md5`, MinerU `tier` and `ocr_mode`, the chunker version and the index's effective chunking, the payload version, the enrichment settings (or null), and the definitions of the index's chunk-level vectors with their endpoints' model (its `cache_as` name, else its ID), configured `dimensions` and `document_prefix`. Parent-item metadata SHALL NOT be part of it.

#### Scenario: Embedding model changes
- **WHEN** the model of an endpoint used by index `main` changes
- **THEN** `main`'s fingerprints change and the next sync re-embeds it, while other indexes stay unchanged

#### Scenario: Chunking option changes
- **WHEN** `[chunking].target_chars` changes
- **THEN** every index without its own `target_chars` is re-chunked, reusing cached MinerU results

#### Scenario: Model moves to another host
- **WHEN** an endpoint's `base_url` changes and its model does not
- **THEN** no fingerprint changes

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
`sync --all` SHALL delete points of attachments that are indexed in the collection but absent from the complete listing. It SHALL delete nothing when the listing is empty or when any parent's attachment listing failed. When the deletion set exceeds half of the indexed attachments and more than 10 attachments, it SHALL refuse to delete unless `--force` is given. Selector-scoped syncs SHALL NOT delete points of absent attachments.

#### Scenario: Incomplete listing
- **WHEN** listing the attachments of any parent item fails during `sync --all`
- **THEN** no points of absent attachments are deleted and the run reports that deletion was skipped because the listing is incomplete

#### Scenario: Attachment trashed in Zotero
- **WHEN** an indexed PDF is deleted from Zotero and `sync --all` runs
- **THEN** its points are deleted

#### Scenario: Suspicious listing
- **WHEN** the local API returns only 3 of 200 indexed attachments
- **THEN** no points are deleted, the run reports the refused deletion count, and the exit status is non-zero

### Requirement: Collections SHALL be ensured idempotently
Before writing, sync SHALL ensure each index's collection: create it if absent with the index's named vectors (cosine dense vectors of their endpoint's dimension, sparse BM25 vectors with the IDF modifier) and the declared payload indexes; and fail with guidance to run `index rebuild --all --index NAME` if its vectors differ from the configuration.

#### Scenario: Vector added to an index
- **WHEN** a vector is added to `[indexes.main].vectors` after its collection exists
- **THEN** sync fails before writing, naming the vector and suggesting `laboro index rebuild --all --index main`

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
`sync --dry-run` SHALL list each target as a plan row with its action (`index`, `reindex`, `update-metadata`, `unchanged`, `skip`, `delete`) and print totals. To do so it reads only Zotero, the cache directory and the collection. It SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant, or take the lock. If the collection is absent, every target is planned as `index`.

#### Scenario: Dimensions not configured
- **WHEN** an endpoint has no `dimensions`
- **THEN** the configuration fails to load before anything is planned; with `dimensions` set, the dry run uses the configured sizes and never contacts the endpoint

#### Scenario: Dry run with Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the dry run fails with a connection error naming the configured URL

### Requirement: Writing commands SHALL hold one advisory lock
Non-dry-run `extract`, `sync` and `rebuild` SHALL hold a non-blocking exclusive OS file lock on `<cache_dir>/index.lock` for their duration. If the lock is already held, the command SHALL fail immediately with a message that another index command is running. The MCP server and dry runs SHALL NOT take the lock.

#### Scenario: Two syncs
- **WHEN** a second `index sync --all` starts while one is running
- **THEN** it exits non-zero without contacting any service

### Requirement: Progress SHALL be reported per attachment
Each processed attachment SHALL produce one result row on stderr with its change symbol, parent title, attachment key, each index's action with its point count or error, and elapsed time, and the run SHALL end with a summary that counts actions and failures. When stderr is not a terminal, output SHALL be line-oriented without control sequences. Output SHALL NOT include secrets or the local paths of attachment files.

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

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL, the indexes with their collections and vectors and the embedding endpoints as trees with one setting per line, MinerU URL and tier, and the concurrency of each remote service. When stderr is a terminal, they SHALL show a bar per working stage, an overall row when the run has more than one stage, and the list of items in flight.

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the extract, enrich and embed bars advance independently, the items in flight are listed below the overall row, and result lines scroll above them

#### Scenario: Extraction only
- **WHEN** `index extract --all` runs in a terminal with several PDFs to extract
- **THEN** one row shows the extract bar, the pages extracted of the pages to extract, the elapsed time and the time left, and no overall row follows it

### Requirement: Status SHALL be read-only
`index status` SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant or the cache, or take the lock. It SHALL accept the selectors of `sync`, default to `--all`, and print JSON on stdout with `--json`. An unreachable service SHALL be reported in its section without stopping the report, and the exit status SHALL then be non-zero.

#### Scenario: Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the Qdrant section names the configured URL and the error, the Zotero and cache sections are still reported, and the exit status is non-zero

### Requirement: Status SHALL report the index and its services
`index status` SHALL report the configuration in use as in the progress header; for Qdrant, the server version, the dashboard URL on its REST port and per index whether its collection exists, its point count, its vectors' and payload storage size, and whether its layout (named vectors, sizes, distance, BM25 modifier) matches the configuration; and per cache, its entries and their total size. A size Qdrant does not report SHALL be shown as unknown without failing the section.

#### Scenario: Collection absent
- **WHEN** the configured collection does not exist
- **THEN** status reports that the collection is absent and every attachment in scope as not indexed

#### Scenario: Collection sizes
- **WHEN** Qdrant's telemetry reports 3,546,010 vector bytes and 1,011,840 payload bytes for `laboro_main`
- **THEN** status shows `vectors 3.4 MiB, payload 988.1 KiB` for its index, and the JSON output holds both byte counts

#### Scenario: Telemetry unavailable
- **WHEN** the REST telemetry request fails
- **THEN** the sizes are shown as unknown with the error, and the Qdrant section and exit status are otherwise unaffected

#### Scenario: Dashboard link
- **WHEN** the configured REST URL is `http://localhost:6333/`
- **THEN** the Qdrant section shows `dashboard http://localhost:6333/dashboard`, a link on a terminal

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
Enrichment chat requests and embedding requests from all attachments SHALL share limits of `[models.NAME].concurrency` requests in flight per chat model and `[embeddings.NAME].concurrency` per embedding endpoint. Retries SHALL count against the same limit.

#### Scenario: Many small attachments
- **WHEN** twenty attachments are ready to embed and `[embeddings.qwen3].concurrency = 4`
- **THEN** at most four embedding requests are in flight at any time

### Requirement: Concurrent processing SHALL keep per-attachment guarantees
An attachment's points SHALL be written only after all its chunks are embedded, and its stale points SHALL be deleted only after its new points are written. A failure in any stage SHALL fail only that attachment and write nothing for it. Deletions of absent attachments SHALL run after every target has finished. Interrupting the command SHALL write nothing partial for unfinished attachments.

#### Scenario: One attachment fails while others continue
- **WHEN** the embedding of one attachment fails while three others are being enriched
- **THEN** the three others are written, the failed one keeps its previous points, and the exit status is non-zero

### Requirement: Progress SHALL be weighted by pages
Page counts SHALL be read from the PDFs before extraction, from the cached MinerU result for cached attachments, and estimated from the file size when neither is available until the real count is known. The extraction bar SHALL count pages, the enrichment bar requests and the embedding bar chunks; writing SHALL have no bar.

#### Scenario: One long and many short papers
- **WHEN** a sync covers one 300-page thesis and ten 10-page papers and the ten papers are extracted
- **THEN** the extraction bar shows 100 of 400 pages, not ten of eleven documents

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

### Requirement: The CLI SHALL search with a profile
`laboro index search QUERY` SHALL run a retrieval profile (`--profile`, default `[retrieval].default`) with `--limit` (default 10) and an optional `--filter` (a JSON filter object, as `zotero_semantic_search` accepts it) and print the hits and the search's spend, or with `--json` an object with `hits` (as `zotero_semantic_search` returns them) and `usage`. It SHALL take no lock and write nothing but its usage log line.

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
On a terminal, command output SHALL style section titles, labels, outcomes, change symbols, level markers and `≈`; without a terminal or with `NO_COLOR` set it SHALL be plain text with the same lines. `index status` SHALL colour coverage counts like plan rows.

#### Scenario: Piped status
- **WHEN** `laboro index status | cat` runs
- **THEN** the output contains no escape sequences

### Requirement: Eval SHALL measure abstention
An eval query MAY set `answer = false` to say the library holds no answer. Per profile, `index eval` SHALL report how many answerable queries returned no hits and how many unanswerable queries returned no hits, and SHALL compute recall, MRR and nDCG over answerable queries only.

#### Scenario: A threshold that abstains
- **WHEN** a thresholded profile returns nothing for two of three unanswerable queries and for one of 40 answerable ones
- **THEN** eval reports 2 of 3 abstentions and 1 of 40 empty answerable queries, and the empty answerable query counts as a miss in recall

### Requirement: Estimates SHALL use only what the run measured
No rate, weight or duration SHALL be assumed before the run measures it. Until one unit of a stage has completed, the stage SHALL show an indeterminate indicator instead of a bar and no time left.

#### Scenario: Nothing extracted yet
- **WHEN** several documents are being parsed and none has been extracted
- **THEN** the extraction row shows a moving indicator and no time left

### Requirement: Stage time left SHALL come from working time
Extraction's time left SHALL be the end of its timeline from measured phases. Enrichment's and embedding's SHALL be the mean working time per request or chunk, excluding time spent waiting in the queue and units answered from a cache, times the requests or chunks left, divided by the service's concurrency. Each embedding endpoint SHALL be measured with its own mean and concurrency, and the embedding time left SHALL be the sum over the endpoints.

#### Scenario: Two embedding endpoints
- **WHEN** endpoint a (one request at a time) has 8 chunks left at 1 s each and endpoint b (two at a time) 16 chunks at 0.5 s each
- **THEN** the embedding time left is 8 s + 4 s = 12 s

#### Scenario: Waiting is not work
- **WHEN** enrichment requests wait a minute for an extracted document and each then takes two seconds
- **THEN** the enrichment time left is computed from two seconds per request

#### Scenario: Cache hits are not work
- **WHEN** 32 chunks come from the cache and 32 are embedded in 16 s
- **THEN** the embedding time left is computed from 0.5 s per chunk

#### Scenario: Documents not chunked yet
- **WHEN** one of ten documents has been enriched with 4 requests at 10 s each and nothing is queued
- **THEN** the enrichment bar shows `4/≈40` and 6 minutes left

### Requirement: The overall row SHALL show the share of the estimated total time
The overall row SHALL show elapsed ÷ (elapsed + time left) as a percentage that never decreases, with the elapsed time and the time left. While any running stage is unmeasured, it SHALL show an indeterminate indicator and that there is no estimate yet. A run with a single stage SHALL show the elapsed time and the time left on that stage's row instead of an overall row.

#### Scenario: Half way
- **WHEN** a run has taken 10 minutes and its time left is 10 minutes
- **THEN** the overall row shows 50%, `10m 00s` elapsed and `10m 00s` left

#### Scenario: Looking up identifiers
- **WHEN** `item enrich` looks up eleven identifiers
- **THEN** the lookup row shows the identifiers done, the elapsed time and the time left, and there is no overall row

### Requirement: The time left SHALL follow the pipeline
Each stage SHALL be estimated to end at the later of the previous stage's end plus its own work on the last document from that stage, and its own remaining work at its measured rate. Work still to come SHALL be the queued units plus the pages not yet extracted times the units per page measured so far.

#### Scenario: Extraction is the bottleneck
- **WHEN** extraction has 30 minutes left and enrichment and embedding keep up with it
- **THEN** the time left is 30 minutes plus the enrichment and embedding of the last document

### Requirement: Items in flight SHALL be listed with their stages
Below the bars, the terminal display SHALL list the documents in flight in queue order, each with a spinner, a clock since queued, its title in italics fitted to the width, its pages and each stage's state: extraction as `queued`, `uploading`, `extracting`, `downloading`, then `extracted ✓`; others as `enriching 10/30`, with a total final when the stage starts. A finished document SHALL show a check mark, stop its clock, fade and leave the list; the list SHALL fit the terminal height.

#### Scenario: A document moves to embedding
- **WHEN** a document has been extracted, 10 of its 30 enrichment requests are done and 5 of 100 chunks are embedded
- **THEN** its line reads `extracted ✓, enriching 10/30, embedding 5/100`

#### Scenario: A document finishes
- **WHEN** a document's points are written
- **THEN** its spinner becomes a check mark, its clock stops and its line fades and is removed

#### Scenario: A document waits at MinerU
- **WHEN** a document's PDF has been uploaded and MinerU reports its file `pending` while it parses another
- **THEN** the document's line shows `queued`, and `extracting` once MinerU reports it `running`

#### Scenario: Several vectors and indexes
- **WHEN** a document starts embedding `body` and an equation vector in two indexes
- **THEN** its embedding total already counts every input of all of them

### Requirement: One document SHALL show only its line
A run with one document SHALL show only that document's line and the elapsed time on a terminal, without stage bars or a percentage.

#### Scenario: One long thesis
- **WHEN** a run indexes a single 300-page thesis that MinerU is parsing
- **THEN** the display shows its line with `extracting` and its clock, and no page bar

### Requirement: Displayed times SHALL share one format and tick smoothly
Every time on the terminal display and in `index status` SHALL use one format (`12.3s`, `4m 05s`, `2h 03m`). The display SHALL redraw at least every 100 ms.

#### Scenario: A short run
- **WHEN** a document has been running for 8 seconds
- **THEN** its clock advances in tenths of a second

### Requirement: Plan and result rows SHALL start with a change symbol
Every row of a plan or result (sync, rebuild, extract, their dry runs) SHALL start with `+` for something new, `~` for a change, `-` for a deletion, `=` for nothing changing and `!` for a failure, coloured green, yellow, red, dim and red on a terminal. Sync rows SHALL then show the action, the index, the title (or `(untitled)`), the key and the detail. Summary lines with `key=value` counts SHALL keep their form.

#### Scenario: Dry run of a changed library
- **WHEN** a dry run plans one new attachment, one re-index, one deletion and one unchanged attachment
- **THEN** their rows start with `+ index`, `~ reindex`, `- delete` and `= unchanged`, and the totals line is unchanged

#### Scenario: A skipped attachment
- **WHEN** a sync skips an attachment that is not an indexable PDF
- **THEN** its row shows `skip`, the parent item's title and the attachment key in the same columns as the other rows

### Requirement: Log lines SHALL share one format on their own line
Warnings, errors and notes SHALL be printed as a level marker (`error:`, `warning:`, `note:`) and the message, also for `tracing` events. During a progress display they SHALL be printed above it, each starting on its own line.

#### Scenario: A refused deletion during a sync
- **WHEN** a live sync refuses a large deletion
- **THEN** a line `warning: …` appears above the bars, not inside a bar's line

### Requirement: Estimated values SHALL be marked
Every estimated value in text output SHALL be preceded by `≈`, and measured or recorded values SHALL have none. Exact zeros and unknown values SHALL take no `≈`.

#### Scenario: Cost to index the rest
- **WHEN** status estimates $1.20 to index the attachments in scope that are not indexed
- **THEN** the row reads `≈ $1.20`, while the recorded cost of the index reads without `≈`

### Requirement: Rows with titles SHALL fit the terminal
On a terminal, plan, result and item rows SHALL shorten only their title, with `…`, so that the row fits the terminal width. Piped output SHALL keep rows whole.

#### Scenario: A long title in a dry run
- **WHEN** a dry run on an 80-column terminal plans an attachment with a 200-character title
- **THEN** its row fits 80 columns and still shows the action, index and attachment key

### Requirement: Extraction SHALL be estimated from measured phases
Upload (bytes per second), processing (seconds per page over the server's busy time, the union of the parse intervals) and download (bytes per second, result bytes per page) SHALL be measured per document. The extraction end SHALL be the later of the last upload plus that document's parse, the first upload plus the remaining parsing, each followed by the last download, and all downloads. `[mineru].concurrency` SHALL NOT enter it.

#### Scenario: A server that parses one document at a time
- **WHEN** two 10-page documents each parsed in 20 s one after the other, uploads and downloads took no measurable time, and 30 pages wait at MinerU
- **THEN** the extraction time left is 60 s, whatever `[mineru].concurrency` is

#### Scenario: A server that parses two at once
- **WHEN** two 10-page documents parsed in 40 s each over the same 40 s
- **THEN** processing is measured at 2 s per page, not 4 s

#### Scenario: Nothing downloaded yet
- **WHEN** the first document has been uploaded and parsed but its result is still downloading
- **THEN** the extract row shows a moving indicator and no time left

### Requirement: Rebuild SHALL replace only the selection when the layout allows
Before writing, `rebuild` SHALL read each selected index's collection. A missing collection SHALL be created and the selection indexed. In a collection whose layout matches the configuration, it SHALL delete and re-index the points of the selected attachments, rewrite the document points of the selected items, and leave other points untouched; with `--all` it SHALL delete absent attachments and items like `sync --all`, with the same guard.

#### Scenario: One item of a matching collection
- **WHEN** `index rebuild --item ABCD1234` runs on a collection with a matching layout
- **THEN** that item's attachments are re-indexed and the points of every other attachment are unchanged

#### Scenario: Missing collection
- **WHEN** `index rebuild --collection Thesis` runs and the index's collection does not exist
- **THEN** it creates the collection and indexes the collection's attachments only

#### Scenario: Re-index fails
- **WHEN** an attachment of an in-place rebuild fails to embed
- **THEN** its previous points remain and the exit status is non-zero

### Requirement: Rebuild SHALL guard the recreation of a collection
When a collection's layout differs from the configuration, `rebuild` SHALL recreate it and SHALL first report the attachments and items indexed in it but outside the selection: their counts and up to five titles. Without `--force` it SHALL refuse any removal, before writing, with a hint to add `--force` or widen the selection, and exit non-zero. With `--all`, it SHALL refuse only what `sync --all` refuses: an incomplete listing or a large share.

#### Scenario: Layout changed, one item selected
- **WHEN** a vector was added to `main` and `index rebuild --item ABCD1234` runs while 40 other attachments are indexed
- **THEN** it warns that 40 attachments would be removed, naming the first titles, writes nothing and exits non-zero

#### Scenario: Forced
- **WHEN** the same rebuild runs with `--force`
- **THEN** it warns, recreates the collection and indexes the selected item only

#### Scenario: Whole library
- **WHEN** a vector was added to `main` and `index rebuild --all` runs while 2 indexed attachments are no longer in the library
- **THEN** it warns about those 2, recreates the collection and indexes the library without `--force`

### Requirement: Rebuild dry run SHALL show the plan
`rebuild --dry-run` SHALL print, per index, whether the collection is created, rebuilt in place or recreated with the layout differences, the warning of what a recreation removes and whether it would be refused, then the target rows and totals of `sync --dry-run`. It SHALL read only Zotero, the cache directory and the collections, take no lock and contact neither MinerU nor an embedding endpoint.

#### Scenario: Dry run of a refused recreation
- **WHEN** `index rebuild --item ABCD1234 --dry-run` runs on a collection whose layout differs
- **THEN** it prints the recreate row, the removal warning and that it would be refused without `--force`, writes nothing and exits non-zero

### Requirement: Rebuild SHALL check MinerU before removing points
When a selected attachment has no cached extraction, `rebuild` SHALL check that the MinerU server is reachable before it deletes points or recreates a collection.

#### Scenario: MinerU down
- **WHEN** MinerU is unreachable and a selected attachment is not in the extraction cache
- **THEN** rebuild fails before changing any collection

### Requirement: Eval SHALL grade passages, check elements and split queries
A relevant passage SHALL have `grade` 1–3 (default 1); nDCG@10 SHALL credit each passage once, at its first hit, with its grade. A query's `element` (such as `equation 3`) SHALL be reported as the share of such queries with a relevant hit in the first 10 showing it. `split` SHALL be `dev` (default) or `test`; `--split dev|test|all` (default `dev`) SHALL select the queries run.

#### Scenario: Graded passages
- **WHEN** a query has passages of grades 3 and 1 and the grade-1 passage is the first hit
- **THEN** the query's rank is 1 and its nDCG@10 is below 1

#### Scenario: Test split
- **WHEN** eval runs with `--split test`
- **THEN** only queries with `split = "test"` run, keeping their positions in the file

### Requirement: Enrichment SHALL describe each element once per target
Sync SHALL send each context region outside bibliography and front matter to the `context` model, and each equation run, figure and table outside bibliography chunks to its kind's model, with a versioned prompt per kind whose context marks the element (`[Equation (4)]`) and gives it once; a `vision = true` model SHALL get a figure's image crop as a data URL. Answers SHALL be cached by target, model, prompt version, window and input (with image bytes), which the fingerprint covers.

#### Scenario: Model change of one target
- **WHEN** `[enrichment.figures]` moves to another model
- **THEN** only figure descriptions are requested again; context, equation and table descriptions come from the cache

#### Scenario: Figure image
- **WHEN** a figure with an image is enriched by a vision model
- **THEN** the request carries the image as a `data:image/...;base64,` URL

#### Scenario: One description, two uses
- **WHEN** an equation of chunk 4 is described
- **THEN** the equation point embeds it as its `description` part and chunk 4's vectors with `element_descriptions` embed it as a context line

#### Scenario: Element in its context
- **WHEN** Equation (4) is described
- **THEN** the prompt's context shows `[Equation (4)]` where the equation stands and its LaTeX appears only in the `<latex>` block

### Requirement: Excluded items and attachments SHALL stay out of the index
An item or attachment carrying the exclusion tag SHALL not be indexed: an excluded item has no chunk or document points, an excluded attachment no chunk points. Every sync SHALL remove the points of excluded items and attachments in its listing, planned as `delete … excluded`, without the absence guard, and `index status` SHALL count them.

#### Scenario: Excluding an indexed paper
- **WHEN** an indexed item is given the `laboro-exclude` tag and `index sync --collection C` runs over its collection
- **THEN** its chunk and document points are removed and the output lists them as excluded

#### Scenario: Excluding one attachment
- **WHEN** one of an item's two PDFs carries the tag
- **THEN** only the other PDF is indexed

### Requirement: Items SHALL be tagged with their state per index
With `[tags].states = true`, `index sync` (not as a dry run) SHALL tag each item of its listing with `<state>:<index>` per index it covers: the least finished state of the item's targets there (failed, not indexed, reindex, stale metadata, indexed). `index status --tag` SHALL write the states it plans. Excluded items SHALL lose their state tags.

#### Scenario: After a sync
- **WHEN** a sync indexes an item's PDF in `main` and fails in `hier`
- **THEN** the item carries `laboro-indexed:main` and `laboro-failed:hier`, and its other tags are unchanged

#### Scenario: Status after a configuration change
- **WHEN** a vector of `main` changed and `index status --tag` runs
- **THEN** the indexed items carry `laboro-reindex:main` instead of `laboro-indexed:main`

### Requirement: State tags SHALL be written only when they change
An item SHALL be written only when its set of laboro state tags changes, keeping its other tags and their types. A failed write SHALL be a warning.

#### Scenario: Conflict
- **WHEN** an item was edited in Zotero after the listing read it
- **THEN** its tag write is skipped with a warning and the run continues

#### Scenario: Nothing changed
- **WHEN** a second sync finds every item in the state its tags name
- **THEN** no item is written

### Requirement: Enrichment windows SHALL end between blocks
The section text of a context or element prompt SHALL be cut between paragraphs and, inside the paragraph at its focus, between lines (table rows) or sentences; only a single line or sentence longer than the window SHALL be cut at words.

#### Scenario: Table larger than the window
- **WHEN** a 1,500-character window centres on a 2,000-character table
- **THEN** the window holds whole rows of it and no cut row

### Requirement: Element prompts SHALL give the text that mentions the element
An element's prompt SHALL mark the element and every other figure and table in its section text (`[Table 2]`), and SHALL add a `<mentions>` block with at most three windows of at most 400 characters around its in-text mentions (the mentioning sentence and the next), in document order, leaving out those the section text holds.

#### Scenario: Table discussed in its section
- **WHEN** Table 3 is placed in section 4.3, where Figure 6 also stands
- **THEN** its context is the prose of 4.3 with `[Table 3]` and `[Figure 6]` and no rows of another table

#### Scenario: Mention in another section
- **WHEN** Figure 2 stands in the introduction and section 3.1 says "Figure 2 shows the input events"
- **THEN** the prompt's `<mentions>` block holds that sentence

### Requirement: Stage bars SHALL show their average rate
Each stage bar SHALL show, after its counts, the units its service completed by work divided by the time from the stage's first unit's start to its latest unit's end, per second, minute or hour, whichever reads at least one. Units answered from a cache SHALL not count, and idle time after the latest unit SHALL not lower the rate.

#### Scenario: Embedding with cache hits
- **WHEN** 10 chunks come from the cache and 20 are embedded by one request from 2 s to 6 s, and the run then waits
- **THEN** the embed bar shows `5/s`

### Requirement: Stage bars SHALL show their cost so far
A stage bar whose stage sends model requests SHALL show, after its rate, what its requests cost so far at the configured prices. Enrichment and embedding SHALL count on their own bars; a run without stages SHALL count every request on its one bar. A sum with unpriced requests SHALL be marked `≥`; a stage with no priced request SHALL show `unpriced`.

#### Scenario: One request without a price
- **WHEN** enrichment requests cost $0.0125 at the configured prices and one more request's model has no price
- **THEN** the enrich bar shows `≥ $0.013`

### Requirement: Stage bars SHALL show whether their stage has work in hand
Each stage bar SHALL start with a mark: a spinner while the stage has units queued or in flight (for extraction: a started attachment not yet extracted), `·` while it has none but attachments still to reach it, and `✓` once no attachment has work left for it. A finished stage bar SHALL end with `took` and the span from its first unit's start to its last unit's end, and keep its average rate.

#### Scenario: Embedding waits for enrichment
- **WHEN** every chunked attachment is embedded and the next is still being enriched
- **THEN** the embed bar shows `·` and the enrich bar a spinner

#### Scenario: Stage finished
- **WHEN** no unfinished attachment has extraction left
- **THEN** the extract bar shows `✓`

#### Scenario: Finished stage beside a running one
- **WHEN** enrichment has answered every request in 2 s and embedding still runs
- **THEN** the enrich bar shows `✓`, its average rate and `took 2.0s`, and the embed bar its time left

### Requirement: Every run SHALL reach an overall estimate
Every path through a run SHALL lead to an overall estimate. A stage whose units have all come from the caches, with no request sent, SHALL be taken to need no time for its remaining units until a request is measured. An embedding endpoint with no measured request SHALL use the embedding stage's mean time per chunk. An attachment parsing for longer than its pages measure SHALL count as due now rather than remove the extraction estimate. Finished and failed attachments SHALL leave the estimate.

#### Scenario: Enrichment from the caches
- **WHEN** the first document's enrichment came entirely from the cache and the second is not enriched yet
- **THEN** the overall row shows an estimate once the first is embedded

#### Scenario: Failed endpoint
- **WHEN** an attachment's first request to an endpoint fails and other attachments still need that endpoint
- **THEN** the estimate uses the embedding stage's mean time per chunk for it

### Requirement: Search hits SHALL print as blocks
`laboro index search` SHALL print each hit as a block, separated by a blank line: the rank and title; the first creator, year, pages (a run of pages as a range), item key, level and score; the section path; the link; the matched elements; and the excerpt behind a bar, in italics on a styled terminal and wrapped to its width. Lines SHALL fit the terminal's width.

#### Scenario: Reading the hits on a terminal
- **WHEN** a search prints a chunk hit on pages 117 and 118 to an 80-column terminal
- **THEN** its block shows `pp. 117–118` and no line is wider than 80 columns

### Requirement: Every sync SHALL remove trashed items
Every sync and rebuild SHALL list Zotero's trash and delete the points of indexed attachments and items in it, or whose parent item is, whatever the selection, without the absence guard. `index status` SHALL count them.

#### Scenario: Trashed paper outside a scoped sync
- **WHEN** an indexed paper is moved to Zotero's trash and `index sync --item OTHER` runs
- **THEN** the trashed paper's points are planned as `delete … in trash` and deleted

#### Scenario: Trashed parent
- **WHEN** an item is trashed but its PDF attachment is not
- **THEN** the attachment's points are deleted

### Requirement: Every removal SHALL get its own row
Sync and rebuild, dry run or not, SHALL print one `delete` row per removed attachment or document point: the title its points carry, its key and why (`in trash`, `not in library`, or for a document point `document, …` with `no longer qualifies`). A real run prints it once the points are removed.

#### Scenario: A trashed paper during a sync
- **WHEN** a sync removes the points of the trashed paper "A Paper" with attachment `ABCD2345`
- **THEN** its output holds `- delete main A Paper [ABCD2345] in trash`, not only a count in the totals line

### Requirement: Embeddings SHALL be cached by model and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (the model's `cache_as` name, else its ID, and `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --all --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`

### Requirement: Context notes SHALL be written per region
Each section SHALL be split at paragraph boundaries into the fewest near-equal regions of at most `region_chars` (a longer paragraph is one region). The `context` model SHALL write one note per region, prompted with the region and the section window around it. A chunk SHALL take the note of the region holding most of its characters, the earlier one on a tie; a region no chunk takes SHALL still be requested.

#### Scenario: Two chunks in one region
- **WHEN** a 3,000-character section forms two chunks and `region_chars` is 3,200
- **THEN** one context request is sent and both chunks carry its note

#### Scenario: Long section
- **WHEN** a section has 7,000 characters in paragraphs of about 700
- **THEN** it forms three regions of about 2,300 characters

### Requirement: Enrichment inputs SHALL not depend on chunk sizes
Element and context prompts SHALL be built from the section's blocks in document order after placement, never from chunk texts or pieces, so that `target_chars`, `max_chars` and `min_chars` change no prompt.

#### Scenario: Larger chunks
- **WHEN** `[chunking]` changes `target_chars` from 1,600 to 2,400 and `max_chars` from 3,200 to 4,800, and the index is synced again
- **THEN** no enrichment request is sent and every chunk is embedded again

### Requirement: Re-indexing that needs model requests SHALL wait for --update
Without `--update`, `index sync` SHALL re-index an outdated attachment only from the caches (MinerU result, enrichment outputs, embeddings). On a miss, the attachment SHALL be deferred in that index before any request: its points stay, changed parent metadata is refreshed, and it counts as `deferred`. With `--update`, outdated attachments in the selection SHALL be re-indexed. New attachments and document points SHALL never be deferred.

#### Scenario: Cached re-index
- **WHEN** a chunking option changes and every output is cached
- **THEN** `index sync` re-indexes the attachments without a model request

#### Scenario: Deferred re-index
- **WHEN** the enrichment model changes and its outputs are not cached
- **THEN** `index sync` sends no enrichment request for indexed attachments, counts them as deferred and names `--update`
- **AND** the run succeeds

#### Scenario: Update
- **WHEN** `index sync --update --collection Thesis` runs after that change
- **THEN** the outdated attachments of `Thesis` are re-indexed and others stay deferred

#### Scenario: Not extracted
- **WHEN** the MinerU tier changes
- **THEN** `index sync` extracts nothing for indexed attachments and defers them

### Requirement: A changed embedding space SHALL need --update
Sync SHALL compare each indexed attachment's `index.space` with the index's current space. When one differs, `index sync` without `--update` SHALL fail before writing anything, naming the index and `--update`; a dry run SHALL warn. Points without `index.space` SHALL count as matching.

#### Scenario: Embedding model replaced
- **WHEN** the model of the `body` vector's endpoint changes without `cache_as`
- **THEN** `index sync` writes nothing and fails naming `--update`

#### Scenario: Same model under another name
- **WHEN** the endpoint's model changes to `{ id = "m:flex", cache_as = "m" }` from `m`
- **THEN** the space is unchanged

### Requirement: Dry runs SHALL say why an attachment changes
A `reindex` plan row SHALL say `embedding changed` when the index's embedding space differs from its points', else `content or settings changed`; an `update-metadata` row SHALL say `metadata changed` or `stale points`.

#### Scenario: A changed title
- **WHEN** an indexed item's title changes in Zotero and a dry run plans it
- **THEN** its row reads `~ update-metadata`, the index, the title, the key and `metadata changed`

### Requirement: Extract rows SHALL use the sync columns
`index extract` plan and result rows SHALL show the change symbol, the action (`extract`, `cached`, `skip`, `unavailable`), the parent title, the attachment key and the detail: the source and size in a plan, the chunk count and time taken or the error in a result. A real run SHALL print only result rows and end with one summary, as `index sync` does.

#### Scenario: Extracting one paper
- **WHEN** `index extract` parses one 28-page paper into 76 chunks in 4.8 s
- **THEN** its row reads `+ extract`, the title, the attachment key, `76 chunks` and `(4.8s)`, and no plan row precedes it
