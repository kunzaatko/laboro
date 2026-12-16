## MODIFIED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract` (warm the MinerU cache only), `sync` (extract, chunk, enrich when configured, embed, and write points), `rebuild` (recreate the collection, then run an unscoped sync), `eval` (measure retrieval against a query file) and `status` (report index state and coverage). There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract` or `sync` is invoked
- **THEN** it accepts `--collection NAME` (the exact collection name), repeatable `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` also accepts `--force`

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

### Requirement: Progress SHALL be reported per attachment
Each processed attachment SHALL produce one result line on stderr with its action, parent title, attachment key, chunk count or error, and elapsed time, and the run SHALL end with a summary that counts actions and failures. When stderr is not a terminal, output SHALL be line-oriented without control sequences. Output SHALL NOT include secrets or the local paths of attachment files.

#### Scenario: Summary
- **WHEN** a sync finishes with 10 indexed, 2 unchanged and 1 failed
- **THEN** the summary shows those counts and the exit status is non-zero

#### Scenario: Output piped to a file
- **WHEN** `index sync --all 2> sync.log` runs
- **THEN** the log holds the header, one line per attachment and the summary, with no progress-bar redraws

## ADDED Requirements

### Requirement: Index commands SHALL show context and live progress on a terminal
`extract`, `sync`, `rebuild` and `eval` SHALL start with a header naming the configuration in use: configuration file, Zotero library, Qdrant URL and collection, embedding model, MinerU URL and tier. When stderr is a terminal they SHALL show a live display of completed and total targets, elapsed and estimated remaining time, and the current attachment with its stage (`extract`, `chunk`, `enrich n/m`, `embed`, `write`).

#### Scenario: Long sync on a terminal
- **WHEN** `index sync --all` runs in a terminal
- **THEN** the progress display updates as each stage starts, and result lines scroll above it

### Requirement: Status SHALL be read-only
`index status` SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant or the cache, or take the lock. It SHALL accept the selectors of `sync`, default to `--all`, and print JSON on stdout with `--json`. An unreachable service SHALL be reported in its section without stopping the report, and the exit status SHALL then be non-zero.

#### Scenario: Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the Qdrant section names the configured URL and the error, the Zotero and cache sections are still reported, and the exit status is non-zero

### Requirement: Status SHALL report the index and its services
`index status` SHALL report the configuration in use as in the progress header plus the search mode; for Qdrant, the server version, whether the collection exists, its point count and vector size, and whether the `chunk.text` keyword index exists with the configured parameters; and for the MinerU result cache, the number of cached results and their total size.

#### Scenario: Collection absent
- **WHEN** the configured collection does not exist
- **THEN** status reports that the collection is absent and every attachment in scope as not indexed

### Requirement: Status SHALL report library coverage
Using the sync planner, `index status` SHALL count the PDF attachments in scope that are up to date, need re-indexing, need a metadata update, are not indexed, or would be skipped; with `--all`, the indexed attachments no longer in the library; and the share of the attachments in scope that are up to date, as a percentage.

#### Scenario: Partly indexed library
- **WHEN** 40 of 50 PDF attachments are indexed with current fingerprints, 3 have stale fingerprints and 7 have no points
- **THEN** status reports 40 up to date, 3 to re-index, 7 not indexed and 80% indexed
