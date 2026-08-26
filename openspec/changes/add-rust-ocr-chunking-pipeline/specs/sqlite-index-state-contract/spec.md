## ADDED Requirements

### Requirement: The indexing pipeline SHALL maintain a durable local SQLite indexing-state ledger
The Rust indexing pipeline SHALL maintain a local SQLite database that preserves indexing state across application restarts without relying on Qdrant as the source of truth for current indexing state.

#### Scenario: Application restarts after prior indexing work
- **WHEN** the application starts after one or more prior indexing runs
- **THEN** it can determine local indexing state from the SQLite ledger without querying Qdrant for authoritative current-state reconstruction

### Requirement: The SQLite ledger SHALL record stable Zotero parent and attachment target identities
Each durable indexing target SHALL be identified by its Zotero parent item key and attachment key. Metadata changes SHALL NOT change either target identity. Selecting a Zotero parent item SHALL resolve all compatible attachment targets in V1; more granular attachment selection is outside this change.

#### Scenario: A selected parent has multiple compatible attachments
- **WHEN** an indexing selector resolves a Zotero parent item with multiple compatible attachments
- **THEN** the planner creates one attachment target for each compatible attachment using the same stable parent item key and each attachment's stable key

### Requirement: The SQLite ledger SHALL record indexed Zotero version and indexing timestamp
The SQLite ledger SHALL record, at minimum, the Zotero version that was indexed and the timestamp of the indexing operation for each indexed attachment target.

#### Scenario: Zotero metadata changes after indexing
- **WHEN** the application compares current Zotero state to the locally recorded indexing ledger
- **THEN** it can determine whether metadata has changed since the last indexed Zotero version and whether a vector-payload metadata sync is needed

### Requirement: The SQLite ledger SHALL distinguish orchestrator-owned materialization stages
The SQLite ledger SHALL track source-content identity, Zotero metadata identity/version, extraction-processing identity, reusable artifact-bundle identity, provider-document parser identity, chunk materialization identity, deterministic chunk/point manifest identity, rendering materialization identity when cached, and vector-sync completion separately so changes can be handled independently. Extraction-stage completion SHALL be distinct from chunk and vector-sync completion.

#### Scenario: Metadata changes but attachment bytes do not
- **WHEN** the Zotero version changes while the attachment-content identity remains unchanged
- **THEN** the ledger can identify that OCR cache reuse may still be valid even if Qdrant payload metadata must be refreshed

#### Scenario: Attachment bytes change
- **WHEN** the attachment-content identity changes for an indexed target
- **THEN** the ledger identifies that prior OCR and chunking results are no longer valid for reuse

#### Scenario: Chunker changes but extraction does not
- **WHEN** the attachment-content, extraction-processing, and provider-document identities remain unchanged but the chunker identity changes
- **THEN** the ledger identifies that the existing provider document may be reused while chunks and vector payloads must be rematerialized

### Requirement: The ledger SHALL retain the prior deterministic point and embedding-profile membership for a vector-synchronized target
For every target whose vector synchronization has completed, the ledger SHALL retain or be able to enumerate its prior deterministic point IDs and associated embedding-profile vector names as well as a manifest identity for the complete set. A manifest identity alone SHALL NOT be the sole retained representation of point membership.

#### Scenario: Rechunking produces fewer points
- **WHEN** a target's prior synchronized point set contains points that are absent from its newly materialized deterministic point set
- **THEN** the later Qdrant ingestion capability can enumerate those prior point/profile memberships for profile-specific vector removal or safe whole-point deletion without deleting vectors belonging to another profile or target

#### Scenario: The point set is unchanged
- **WHEN** the newly materialized deterministic point membership equals the retained prior membership
- **THEN** the manifest identity permits the pipeline to recognize that no stale-point removal is required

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

### Requirement: The orchestrator SHALL exclusively operate the ledger
The semantic indexing orchestrator SHALL be the only capability that reads or writes ledger state and decides stage transitions. It SHALL pass a vector synchronization plan containing desired chunks and prior memberships to the Qdrant ingestion capability, receive a confirmed applied result, and commit the corresponding ledger transition only after that result confirms all required Qdrant lifecycle writes. The Qdrant capability SHALL NOT read or write the ledger directly.

#### Scenario: Qdrant synchronization completes
- **WHEN** Qdrant ingestion returns confirmed operations for an orchestrator-owned vector synchronization plan
- **THEN** the orchestrator commits the corresponding ledger transition, while Qdrant ingestion has neither read nor written ledger state

### Requirement: The ledger SHALL support deterministic plan classifications and atomic stage completion
The ledger SHALL support classifying a resolved attachment target as unchanged, payload metadata refresh required, extraction required, reusable extraction requiring chunk rematerialization, or unavailable for the selected configuration. It SHALL record a stage as complete only after that stage's durable side effect succeeds. Vector-sync completion SHALL be recorded only after its idempotent vector write succeeds; an uncertain or failed write SHALL remain retryable through deterministic point identities rather than treating Qdrant as state authority.

#### Scenario: Zotero metadata changes while indexed content remains stable
- **WHEN** the Zotero metadata/version changes while attachment-content, extraction-processing, provider-document, and chunk-materialization identities remain unchanged
- **THEN** the planner classifies the attachment target as requiring payload metadata refresh, reuses its existing deterministic point IDs, and does not require extraction, provider-document construction, chunking, or embedding

#### Scenario: An extract-only job succeeds
- **WHEN** `index extract` successfully persists a validated artifact bundle
- **THEN** the ledger records extraction-stage completion and artifact identity but does not record chunk or vector-sync completion

#### Scenario: Vector synchronization fails after planning
- **WHEN** a later indexing job cannot confirm its vector write
- **THEN** the ledger does not record vector-sync completion and a retry can repeat deterministic upserts
