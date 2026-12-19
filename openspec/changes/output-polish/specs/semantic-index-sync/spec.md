## MODIFIED Requirements

### Requirement: Dry run SHALL plan without side effects
`sync --dry-run` SHALL list each target as a plan row with its action (`index`, `reindex`, `update-metadata`, `unchanged`, `skip`, `delete`) and print totals. To do so it reads only Zotero, the cache directory and the collection. It SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant, or take the lock. If the collection is absent, every target is planned as `index`.

#### Scenario: Dimensions not configured
- **WHEN** an endpoint has no `dimensions`
- **THEN** the configuration fails to load before anything is planned; with `dimensions` set, the dry run uses the configured sizes and never contacts the endpoint

#### Scenario: Dry run with Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the dry run fails with a connection error naming the configured URL

### Requirement: Progress SHALL be reported per attachment
Each processed attachment SHALL produce one result row on stderr with its change symbol, parent title, attachment key, each index's action with its point count or error, and elapsed time, and the run SHALL end with a summary that counts actions and failures. When stderr is not a terminal, output SHALL be line-oriented without control sequences. Output SHALL NOT include secrets or the local paths of attachment files.

#### Scenario: Summary
- **WHEN** a sync finishes with 10 indexed, 2 unchanged and 1 failed
- **THEN** the summary shows those counts and the exit status is non-zero

#### Scenario: Output piped to a file
- **WHEN** `index sync --all 2> sync.log` runs
- **THEN** the log holds the header, one line per attachment and the summary, with no progress-bar redraws

### Requirement: Status SHALL report the index and its services
`index status` SHALL report the configuration in use as in the progress header; for Qdrant, the server version and per index whether its collection exists, its point count, its vectors' and payload storage size, and whether its layout (named vectors, sizes, distance, BM25 modifier) matches the configuration; and per cache, its entries and their total size. A size Qdrant does not report SHALL be shown as unknown without failing the section.

#### Scenario: Collection absent
- **WHEN** the configured collection does not exist
- **THEN** status reports that the collection is absent and every attachment in scope as not indexed

#### Scenario: Collection sizes
- **WHEN** Qdrant's telemetry reports 3,546,010 vector bytes and 1,011,840 payload bytes for `laboro_main`
- **THEN** status shows `vectors 3.4 MiB, payload 988.1 KiB` for its index, and the JSON output holds both byte counts

#### Scenario: Telemetry unavailable
- **WHEN** the REST telemetry request fails
- **THEN** the sizes are shown as unknown with the error, and the Qdrant section and exit status are otherwise unaffected

### Requirement: Terminal output SHALL be styled
On a terminal, command output SHALL style section titles, labels, outcomes, change symbols, level markers and `≈`; without a terminal or with `NO_COLOR` set it SHALL be plain text with the same lines. `index status` SHALL colour coverage counts like plan rows.

#### Scenario: Piped status
- **WHEN** `laboro index status | cat` runs
- **THEN** the output contains no escape sequences

## ADDED Requirements

### Requirement: Plan and result rows SHALL start with a change symbol
Every row of a plan or result (sync, rebuild, extract, their dry runs) SHALL start with `+` for something new, `~` for a change, `-` for a deletion, `=` for nothing changing and `!` for a failure, coloured green, yellow, red, dim and red on a terminal. Summary lines with `key=value` counts SHALL keep their form.

#### Scenario: Dry run of a changed library
- **WHEN** a dry run plans one new attachment, one re-index, one deletion and one unchanged attachment
- **THEN** their rows start with `+ index`, `~ reindex`, `- delete` and `= unchanged`, and the totals line is unchanged

### Requirement: Log lines SHALL share one format on their own line
Warnings, errors and notes SHALL be printed as a level marker (`error:`, `warning:`, `note:`) and the message, also for `tracing` events. During a progress display they SHALL be printed above it, each starting on its own line.

#### Scenario: A refused deletion during a sync
- **WHEN** a live sync refuses a large deletion
- **THEN** a line `warning: …` appears above the bars, not inside a bar's line

### Requirement: Estimated values SHALL be marked
Every estimated value in text output SHALL be preceded by `≈`, and measured or recorded values SHALL have none. Exact zeros and unknown values SHALL take no `≈`.

#### Scenario: Cost to index the rest
- **WHEN** status estimates $1.20 to index the attachments in scope that are not indexed
- **THEN** the row reads `≈ $1.20`, while the recorded cost of the index reads without `≈`

### Requirement: Rows with titles SHALL fit the terminal
On a terminal, plan, result and item rows SHALL shorten only their title, with `…`, so that the row fits the terminal width. Piped output SHALL keep rows whole.

#### Scenario: A long title in a dry run
- **WHEN** a dry run on an 80-column terminal plans an attachment with a 200-character title
- **THEN** its row fits 80 columns and still shows the action, index and attachment key
