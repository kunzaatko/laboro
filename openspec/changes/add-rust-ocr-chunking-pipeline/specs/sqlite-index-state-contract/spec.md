## ADDED Requirements

### Requirement: The indexing pipeline SHALL maintain a durable local SQLite indexing-state ledger
The Rust indexing pipeline SHALL maintain a local SQLite database that preserves indexing state across application restarts without relying on Qdrant as the source of truth for current indexing state.

#### Scenario: Application restarts after prior indexing work
- **WHEN** the application starts after one or more prior indexing runs
- **THEN** it can determine local indexing state from the SQLite ledger without querying Qdrant for authoritative current-state reconstruction

### Requirement: The SQLite ledger SHALL record indexed Zotero version and indexing timestamp
The SQLite ledger SHALL record, at minimum, the Zotero version that was indexed and the timestamp of the indexing operation for each indexed target.

#### Scenario: Zotero metadata changes after indexing
- **WHEN** the application compares current Zotero state to the locally recorded indexing ledger
- **THEN** it can determine whether metadata has changed since the last indexed Zotero version and whether a vector-payload metadata sync is needed

### Requirement: The SQLite ledger SHALL distinguish materialization stages
The SQLite ledger SHALL track source-content identity, extraction-processing identity, provider-document parser identity, Document projection identity when present, chunk materialization identity, rendering materialization identity when cached, and vector-sync completion separately so changes can be handled independently.

#### Scenario: Metadata changes but attachment bytes do not
- **WHEN** the Zotero version changes while the attachment-content identity remains unchanged
- **THEN** the ledger can identify that OCR cache reuse may still be valid even if Qdrant payload metadata must be refreshed

#### Scenario: Attachment bytes change
- **WHEN** the attachment-content identity changes for an indexed target
- **THEN** the ledger identifies that prior OCR and chunking results are no longer valid for reuse

#### Scenario: Chunker changes but extraction does not
- **WHEN** the attachment-content, extraction-processing, and applicable provider-document or Document-projection identities remain unchanged but the chunker identity changes
- **THEN** the ledger identifies that the existing provider document or Document may be reused while chunks and vector payloads must be rematerialized

### Requirement: The SQLite ledger SHALL store the canonical invalidation provenance model
The SQLite ledger SHALL store the canonical provenance model used for invalidation and synchronization decisions.

#### Scenario: Sync logic evaluates whether an indexed target is stale
- **WHEN** the application compares current source and OCR state to previously indexed state
- **THEN** it can evaluate staleness from the stored content provenance and extraction provenance without requiring chunk-location or cache-path fields to be embedded in the provenance model itself

### Requirement: The SQLite ledger SHALL live in a target-appropriate durable local directory
The system SHALL store the SQLite ledger in the OS state directory when available for the target platform and SHALL fall back to a local data directory on targets where `state_dir` is unavailable.

#### Scenario: Target platform exposes a state directory
- **WHEN** the target platform provides a state directory through the selected directories abstraction
- **THEN** the SQLite ledger is placed in that state directory

#### Scenario: Target platform does not expose a state directory
- **WHEN** the target platform does not provide a usable state directory
- **THEN** the SQLite ledger is placed in the configured local data directory instead

### Requirement: The SQLite ledger SHALL be schema-versioned
The SQLite ledger SHALL include explicit schema-versioning so database migrations can be applied safely across application upgrades.

#### Scenario: Application opens an older local ledger
- **WHEN** the application detects that the local SQLite schema version is older than the current expected schema version
- **THEN** it can perform or require a controlled migration before proceeding with stateful indexing work
