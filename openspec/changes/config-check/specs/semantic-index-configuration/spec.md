## ADDED Requirements

### Requirement: Removed keys SHALL name their release and replacement
A key that an earlier release accepted and the current grammar does not SHALL fail loading with one line naming its full path, the release that removed it and what to do instead. One table in code SHALL list these keys. Keys that were never valid SHALL keep the unknown-field error.

#### Scenario: Removed profile key
- **WHEN** `[retrieval.hybrid]` sets `group_by_item = true`
- **THEN** loading fails with `retrieval.hybrid.group_by_item: removed in 0.12.0; delete it`

#### Scenario: Removed namespace
- **WHEN** the configuration contains `[embedding]`
- **THEN** loading fails, naming `embedding`, release 0.7.0 and `[embeddings.NAME]`, `[vectors.NAME]` and `[indexes.NAME]`

#### Scenario: Never valid
- **WHEN** `[mineru]` sets `timeout = 1`
- **THEN** loading fails with the unknown-field error naming `timeout`

### Requirement: The CLI SHALL check the configuration
`laboro config check` SHALL load and resolve the configuration that `--config`, `LABORO_CONFIG_DIR` or discovery selects, without resolving secrets or contacting any service. It SHALL print the file and `ok` (or that built-in defaults apply), or the loading error and exit non-zero.

#### Scenario: Valid file
- **WHEN** the selected file loads
- **THEN** it prints `<file>: ok` and exits zero

#### Scenario: Invalid file
- **WHEN** the selected file sets a removed key
- **THEN** it prints the removed-key error and exits non-zero

## MODIFIED Requirements

### Requirement: Retrieval profiles SHALL describe one query
`[retrieval.NAME]` SHALL declare `description`, `index` and `prefetch` (one or more `{vector, candidates}` with vectors of that index and `candidates` 1–1,000, default 50; each prefetch searches its vector's level), and MAY declare `fusion` (`rrf` with optional `rrf_k`, or `dbsf`; required with several prefetches and rejected with one), `rerank` and `documents`. `group_by_item` SHALL fail loading as a removed key. `[retrieval].default` SHALL name a profile.

#### Scenario: Vector from another index
- **WHEN** a profile on index `main` prefetches a vector `main` does not hold
- **THEN** loading fails, naming the profile and the vector

#### Scenario: Fusion with one prefetch
- **WHEN** a profile has one prefetch and `fusion = "rrf"`
- **THEN** loading fails, naming the profile's `fusion`

#### Scenario: Missing default
- **WHEN** profiles are configured but `[retrieval].default` is absent
- **THEN** loading fails, naming `retrieval.default`

