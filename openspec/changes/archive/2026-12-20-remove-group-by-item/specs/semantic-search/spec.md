## MODIFIED Requirements

### Requirement: Profiles SHALL compile to one Qdrant query
A profile SHALL run as one Query API request: each prefetch queries its vector (dense branches embed the query with their endpoint's `query_prefix`; `bm25` branches send the raw query), restricted to its level and the filters, with `max(candidates, limit)` results; several branches are fused, and the fused result is returned in fused order without grouping. A `documents` stage SHALL first query the document vector and restrict the main query to the returned items.

#### Scenario: Hybrid profile
- **WHEN** a profile prefetches `body` (dense) and `keywords` (bm25) with RRF
- **THEN** one query with two prefetches and RRF fusion is sent, and the query is embedded once

#### Scenario: Papers first
- **WHEN** a profile has `documents = { vector = "paper", candidates = 10 }`
- **THEN** only chunks of the ten best-matching items are returned
