## MODIFIED Requirements

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL, the indexes with their collections and vectors and the embedding endpoints as trees with one setting per line, MinerU URL and tier, and the concurrency of each remote service. When stderr is a terminal, they SHALL show a bar per working stage, an overall row and the list of items in flight.

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the extract, enrich and embed bars advance independently, the items in flight are listed below the overall row, and result lines scroll above them

### Requirement: Progress SHALL be weighted by pages
Page counts SHALL be read from the PDFs before extraction, from the cached MinerU result for cached attachments, and estimated from the file size when neither is available until the real count is known. The extraction bar SHALL count pages, the enrichment bar requests and the embedding bar chunks; writing SHALL have no bar.

#### Scenario: One long and many short papers
- **WHEN** a sync covers one 300-page thesis and ten 10-page papers and the ten papers are extracted
- **THEN** the extraction bar shows 100 of 400 pages, not ten of eleven documents

## ADDED Requirements

### Requirement: Estimates SHALL use only what the run measured
No rate, weight or duration SHALL be assumed before the run measures it. Until one unit of a stage has completed, the stage SHALL show an indeterminate indicator instead of a bar and no time left.

#### Scenario: Nothing extracted yet
- **WHEN** several documents are being parsed and none has been extracted
- **THEN** the extraction row shows a moving indicator and no time left

### Requirement: Stage time left SHALL come from working time
Extraction's time left SHALL be the mean seconds per page of finished MinerU tasks times the pages left; enrichment's and embedding's the mean working time per request or chunk, excluding time spent waiting in the queue, times the requests or chunks left. Each SHALL be divided by the service's concurrency. Each embedding endpoint SHALL be measured with its own mean and concurrency, and the embedding time left SHALL be the sum over the endpoints.

#### Scenario: Two embedding endpoints
- **WHEN** endpoint a (one request at a time) has 8 chunks left at 1 s each and endpoint b (two at a time) 16 chunks at 0.5 s each
- **THEN** the embedding time left is 8 s + 4 s = 12 s

#### Scenario: Waiting is not work
- **WHEN** enrichment requests wait a minute for an extracted document and each then takes two seconds
- **THEN** the enrichment time left is computed from two seconds per request

### Requirement: The overall row SHALL show the share of the estimated total time
The overall row SHALL show elapsed ÷ (elapsed + time left) as a percentage that never decreases, with the elapsed time and the time left. While any running stage is unmeasured, it SHALL show an indeterminate indicator and that there is no estimate yet.

#### Scenario: Half way
- **WHEN** a run has taken 10 minutes and its time left is 10 minutes
- **THEN** the overall row shows 50%, `10m 00s` elapsed and `10m 00s` left

### Requirement: The time left SHALL follow the pipeline
Each stage SHALL be estimated to end at the later of the previous stage's end plus its own work on the last document from that stage, and its own remaining work at its measured rate. Work still to come SHALL be the queued units plus the pages not yet extracted times the units per page measured so far.

#### Scenario: Extraction is the bottleneck
- **WHEN** extraction has 30 minutes left and enrichment and embedding keep up with it
- **THEN** the time left is 30 minutes plus the enrichment and embedding of the last document

### Requirement: Items in flight SHALL be listed with their stages
Below the overall row, the terminal display SHALL list the documents in flight in the order they were queued, each with a spinner, a clock since it was queued, its title in italics truncated to the terminal width, its pages and the state of each of its stages, such as `extracted ✓, enriching 10/30, embedding 5/100`. A finished document SHALL show a check mark, stop its clock, fade and leave the list; the list SHALL fit the terminal height, ending with the number of further documents.

#### Scenario: A document moves to embedding
- **WHEN** a document has been extracted, 10 of its 30 enrichment requests are done and 5 of 100 chunks are embedded
- **THEN** its line reads `extracted ✓, enriching 10/30, embedding 5/100`

#### Scenario: A document finishes
- **WHEN** a document's points are written
- **THEN** its spinner becomes a check mark, its clock stops and its line fades and is removed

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
