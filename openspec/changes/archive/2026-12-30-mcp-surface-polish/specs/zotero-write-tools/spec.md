## MODIFIED Requirements

### Requirement: Write outputs SHALL report per-operation outcomes and conflicts
The system SHALL return structured mutation outcomes for each requested operation rather than only a single top-level success string.

Every write-tool structured result SHALL include `summary`, `context` and `results`, and `warnings` and `partial_failures` when not empty.

`context` SHALL include `library.type`, `library.id`, `source` and `library_version` when available.

Each element of `results` SHALL include `op`, `status` and the primary target key for that operation when one exists. When an operation succeeds, its result SHALL include `new_version` when Zotero provides updated version information. When an operation conflicts, its result SHALL include `message` and `retryable`.

#### Scenario: Batch write partially succeeds
- **WHEN** a write request contains multiple operations and at least one succeeds while another conflicts or fails validation
- **THEN** the MCP returns the individual outcome for each operation and does not collapse the batch into an opaque success or failure message

#### Scenario: Caller receives a conflict outcome
- **WHEN** one operation in a batch conflicts because its object changed while it was written
- **THEN** that operation's structured result carries retry guidance alongside the successful results of the other operations

#### Scenario: Clean write
- **WHEN** every operation succeeds without warnings
- **THEN** the result holds `summary`, `context` and `results` only
