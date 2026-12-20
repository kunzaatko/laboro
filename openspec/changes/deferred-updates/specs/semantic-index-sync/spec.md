## ADDED Requirements

### Requirement: Re-indexing that needs model requests SHALL wait for --update
Without `--update`, `index sync` SHALL re-index an outdated attachment only from the caches (MinerU result, enrichment outputs, embeddings). On a miss, the attachment SHALL be deferred in that index before any request: its points stay, changed parent metadata is refreshed, and it counts as `deferred`. With `--update`, outdated attachments in the selection SHALL be re-indexed. New attachments and document points SHALL never be deferred.

#### Scenario: Cached re-index
- **WHEN** a chunking option changes and every output is cached
- **THEN** `index sync` re-indexes the attachments without a model request

#### Scenario: Deferred re-index
- **WHEN** the enrichment model changes and its outputs are not cached
- **THEN** `index sync` sends no enrichment request for indexed attachments, counts them as deferred and names `--update`
- **AND** the run succeeds

#### Scenario: Update
- **WHEN** `index sync --update --collection Thesis` runs after that change
- **THEN** the outdated attachments of `Thesis` are re-indexed and others stay deferred

#### Scenario: Not extracted
- **WHEN** the MinerU tier changes
- **THEN** `index sync` extracts nothing for indexed attachments and defers them

### Requirement: A changed embedding space SHALL need --update
Sync SHALL compare each indexed attachment's `index.space` with the index's current space. When one differs, `index sync` without `--update` SHALL write no attachment points to that index, report that its embedding models changed, and fail. Points without `index.space` SHALL count as matching.

#### Scenario: Embedding model replaced
- **WHEN** the model of the `body` vector's endpoint changes without `cache_as`
- **THEN** `index sync` writes no attachment points to the index and fails naming `--update`

#### Scenario: Same model under another name
- **WHEN** the endpoint's model changes to `{ id = "m:flex", cache_as = "m" }` from `m`
- **THEN** the space is unchanged

## MODIFIED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract`, `sync`, `rebuild`, `eval` and `status`. `sync`, `rebuild` and `status` SHALL accept repeatable `--index NAME` to restrict them to configured indexes, all indexes by default. `rebuild` SHALL accept the selectors of `sync` and require at least one. There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract`, `sync` or `rebuild` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` and `rebuild` also accept `--force` and `--index`
- **AND** `sync` also accepts `--update`

#### Scenario: No selector
- **WHEN** `index sync` or `index rebuild` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

#### Scenario: One index
- **WHEN** `index sync --all --index small` runs
- **THEN** only the `small` index is written
