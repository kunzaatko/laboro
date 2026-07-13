## ADDED Requirements

### Requirement: Metadata edits SHALL use the Zotero web API
The system SHALL route metadata-edit operations through the Zotero web API rather than the local Zotero API.

#### Scenario: Caller updates an item field
- **WHEN** a caller submits a metadata edit request
- **THEN** the MCP performs the update against the Zotero web API

#### Scenario: Local API is available but write is requested
- **WHEN** the local Zotero API is reachable and a caller requests a metadata edit
- **THEN** the MCP still selects the web API write path

### Requirement: Metadata edits SHALL support optimistic concurrency controls
The system SHALL expose the write-precondition information required to perform safe Zotero updates, including version mismatch behavior.

#### Scenario: Caller supplies an expected version for an update
- **WHEN** the caller includes the required write precondition for a metadata edit
- **THEN** the MCP forwards that precondition and reports the resulting updated version information on success

#### Scenario: Version mismatch occurs during an update
- **WHEN** the Zotero web API rejects an update because the target changed since the supplied version
- **THEN** the MCP returns a structured conflict response that indicates the update must be retried with fresh version information

### Requirement: Partial-update semantics SHALL be first-class
The system SHALL provide a partial metadata update flow that modifies only the fields explicitly supplied by the caller.

#### Scenario: Partial update modifies one field
- **WHEN** a caller requests a partial metadata update for a subset of fields
- **THEN** the MCP updates only those fields and does not require the caller to resend the entire item representation

### Requirement: Write-path integration validation SHALL be supported after the core write phase
The implementation SHALL support integration tests for the write-path behavior against a dedicated Zotero test collection so optimistic concurrency, partial updates, and conflict handling can be verified through real end-to-end write operations.

#### Scenario: Run write-tagged integration tests
- **WHEN** the write-side Zotero core implementation is complete
- **THEN** the project can run write-focused integration tests through the chosen nextest-based integration suite and a corresponding `just` recipe against the dedicated Zotero test collection
