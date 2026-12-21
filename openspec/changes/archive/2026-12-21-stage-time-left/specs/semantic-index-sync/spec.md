## MODIFIED Requirements

### Requirement: Stage time left SHALL come from working time
Extraction's time left SHALL be the end of its timeline from measured phases. Enrichment's and embedding's SHALL be the mean working time per request or chunk, excluding queue waits, times the units left in the run, divided by the service's concurrency. Units left SHALL include those expected from documents not chunked yet; such a total SHALL be shown with `≈`. Each embedding endpoint SHALL be measured with its own mean and concurrency, and the embedding time left SHALL be their sum.

#### Scenario: Two embedding endpoints
- **WHEN** endpoint a (one request at a time) has 8 chunks left at 1 s each and endpoint b (two at a time) 16 chunks at 0.5 s each
- **THEN** the embedding time left is 8 s + 4 s = 12 s

#### Scenario: Waiting is not work
- **WHEN** enrichment requests wait a minute for an extracted document and each then takes two seconds
- **THEN** the enrichment time left is computed from two seconds per request

#### Scenario: Documents not chunked yet
- **WHEN** one of ten documents has been enriched with 4 requests at 10 s each and nothing is queued
- **THEN** the enrichment bar shows `4/≈40` and 6 minutes left
