## MODIFIED Requirements

### Requirement: Retrieval profiles SHALL describe one query
`[retrieval.NAME]` SHALL declare `description`, `index` and `prefetch` (one or more `{vector, candidates}` with vectors of that index and `candidates` 1–1,000, default 50; each prefetch searches its vector's level), and MAY declare `fusion` (`rrf` with optional `rrf_k`, or `dbsf`; required with several prefetches and rejected with one), `rerank` and `documents`. `group_by_item` SHALL fail loading as an unknown key. `[retrieval].default` SHALL name a profile.

#### Scenario: Vector from another index
- **WHEN** a profile on index `main` prefetches a vector `main` does not hold
- **THEN** loading fails, naming the profile and the vector

#### Scenario: Fusion with one prefetch
- **WHEN** a profile has one prefetch and `fusion = "rrf"`
- **THEN** loading fails, naming the profile's `fusion`

#### Scenario: Missing default
- **WHEN** profiles are configured but `[retrieval].default` is absent
- **THEN** loading fails, naming `retrieval.default`
