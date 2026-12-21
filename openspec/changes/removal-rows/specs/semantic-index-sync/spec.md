## MODIFIED Requirements

### Requirement: Status SHALL report the index and its services
`index status` SHALL report the configuration in use as in the progress header; for Qdrant, the server version, the dashboard URL on its REST port and per index whether its collection exists, its point count, its vectors' and payload storage size, and whether its layout (named vectors, sizes, distance, BM25 modifier) matches the configuration; and per cache, its entries and their total size. A size Qdrant does not report SHALL be shown as unknown without failing the section.

#### Scenario: Collection absent
- **WHEN** the configured collection does not exist
- **THEN** status reports that the collection is absent and every attachment in scope as not indexed

#### Scenario: Collection sizes
- **WHEN** Qdrant's telemetry reports 3,546,010 vector bytes and 1,011,840 payload bytes for `laboro_main`
- **THEN** status shows `vectors 3.4 MiB, payload 988.1 KiB` for its index, and the JSON output holds both byte counts

#### Scenario: Telemetry unavailable
- **WHEN** the REST telemetry request fails
- **THEN** the sizes are shown as unknown with the error, and the Qdrant section and exit status are otherwise unaffected

#### Scenario: Dashboard link
- **WHEN** the configured REST URL is `http://localhost:6333/`
- **THEN** the Qdrant section shows `dashboard http://localhost:6333/dashboard`, a link on a terminal

## ADDED Requirements

### Requirement: Every removal SHALL get its own row
Sync and rebuild, dry run or not, SHALL print one `delete` row per removed attachment or document point: the title its points carry, its key and why (`in trash`, `not in library`, or for a document point `document, …` with `no longer qualifies`). A real run prints it once the points are removed.

#### Scenario: A trashed paper during a sync
- **WHEN** a sync removes the points of the trashed paper "A Paper" with attachment `ABCD2345`
- **THEN** its output holds `- delete main A Paper [ABCD2345] in trash`, not only a count in the totals line
