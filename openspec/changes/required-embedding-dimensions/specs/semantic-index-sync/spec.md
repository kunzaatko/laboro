## MODIFIED Requirements

### Requirement: Dry run SHALL plan without side effects
`sync --dry-run` SHALL list each target with its action (`index`, `reindex`, `update-metadata`, `unchanged`, `skip`, `delete`) and print totals. To do so it reads only Zotero, the cache directory and the collection. It SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant, or take the lock. If the collection is absent, every target is planned as `index`.

#### Scenario: Dimensions not configured
- **WHEN** an endpoint has no `dimensions`
- **THEN** the configuration fails to load before anything is planned; with `dimensions` set, the dry run uses the configured sizes and never contacts the endpoint

#### Scenario: Dry run with Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the dry run fails with a connection error naming the configured URL
