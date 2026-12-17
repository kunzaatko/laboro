## MODIFIED Requirements

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL and collection, embedding model, MinerU URL and tier, and the concurrency of each remote service. When stderr is a terminal, `extract`, `sync` and `rebuild` SHALL show one progress bar per stage, each with the attachments it is working on, and an overall bar by pages with elapsed and estimated remaining time; `eval` SHALL show a bar over its queries.

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the extract, enrich, embed and write bars advance independently, and result lines scroll above them

## ADDED Requirements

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
