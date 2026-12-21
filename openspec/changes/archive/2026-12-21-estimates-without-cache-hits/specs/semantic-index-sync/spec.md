## MODIFIED Requirements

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
