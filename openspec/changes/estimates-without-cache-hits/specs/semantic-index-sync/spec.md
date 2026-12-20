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
