## MODIFIED Requirements

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL, the indexes with their collections and vectors and the embedding endpoints as trees with one setting per line, MinerU URL and tier, and the concurrency of each remote service. When stderr is a terminal, they SHALL show a bar per working stage, an overall row when the run has more than one stage, and the list of items in flight.

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the extract, enrich and embed bars advance independently, the items in flight are listed below the overall row, and result lines scroll above them

#### Scenario: Extraction only
- **WHEN** `index extract --all` runs in a terminal with several PDFs to extract
- **THEN** one row shows the extract bar, the pages extracted of the pages to extract, the elapsed time and the time left, and no overall row follows it

### Requirement: Stage time left SHALL come from working time
Extraction's time left SHALL be the end of its timeline from measured phases. Enrichment's and embedding's SHALL be the mean working time per request or chunk, excluding time spent waiting in the queue, times the requests or chunks left, divided by the service's concurrency. Each embedding endpoint SHALL be measured with its own mean and concurrency, and the embedding time left SHALL be the sum over the endpoints.

#### Scenario: Two embedding endpoints
- **WHEN** endpoint a (one request at a time) has 8 chunks left at 1 s each and endpoint b (two at a time) 16 chunks at 0.5 s each
- **THEN** the embedding time left is 8 s + 4 s = 12 s

#### Scenario: Waiting is not work
- **WHEN** enrichment requests wait a minute for an extracted document and each then takes two seconds
- **THEN** the enrichment time left is computed from two seconds per request

### Requirement: The overall row SHALL show the share of the estimated total time
The overall row SHALL show elapsed ÷ (elapsed + time left) as a percentage that never decreases, with the elapsed time and the time left. While any running stage is unmeasured, it SHALL show an indeterminate indicator and that there is no estimate yet. A run with a single stage SHALL show the elapsed time and the time left on that stage's row instead of an overall row.

#### Scenario: Half way
- **WHEN** a run has taken 10 minutes and its time left is 10 minutes
- **THEN** the overall row shows 50%, `10m 00s` elapsed and `10m 00s` left

#### Scenario: Looking up identifiers
- **WHEN** `item enrich` looks up eleven identifiers
- **THEN** the lookup row shows the identifiers done, the elapsed time and the time left, and there is no overall row

### Requirement: Items in flight SHALL be listed with their stages
Below the bars, the terminal display SHALL list the documents in flight in the order they were queued, each with a spinner, a clock since it was queued, its title in italics truncated to the terminal width, its pages and the state of each stage: extraction as `queued`, `uploading`, `extracting`, `downloading`, then `extracted ✓`; others as `enriching 10/30`. A finished document SHALL show a check mark, stop its clock, fade and leave the list; the list SHALL fit the terminal height.

#### Scenario: A document moves to embedding
- **WHEN** a document has been extracted, 10 of its 30 enrichment requests are done and 5 of 100 chunks are embedded
- **THEN** its line reads `extracted ✓, enriching 10/30, embedding 5/100`

#### Scenario: A document finishes
- **WHEN** a document's points are written
- **THEN** its spinner becomes a check mark, its clock stops and its line fades and is removed

#### Scenario: A document waits at MinerU
- **WHEN** a document's PDF has been uploaded and MinerU reports its file `pending` while it parses another
- **THEN** the document's line shows `queued`, and `extracting` once MinerU reports it `running`

## ADDED Requirements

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
