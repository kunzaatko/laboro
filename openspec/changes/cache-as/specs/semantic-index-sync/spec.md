## MODIFIED Requirements

### Requirement: Embeddings SHALL be cached by vector and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (`api`, `base_url`, `model` and `dimensions`, or the model's `cache_as` name and `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --all --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`
