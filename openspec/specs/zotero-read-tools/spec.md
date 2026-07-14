# Zotero Read Tools Specification

## Purpose

Define the MCP read tools for Zotero-native retrieval and search that use the
local Zotero API, and the integration-test infrastructure that validates
end-to-end read behavior against a seeded Zotero read test collection.

This capability is distinct from semantic retrieval (Qdrant-backed search);
the two search modes are not merged.

## Requirements

### Requirement: MCP SHALL expose Zotero-native read tools
The system SHALL provide MCP tools for Zotero-native read operations that use the local Zotero API for item retrieval, child-item retrieval, and metadata-oriented search inputs.

#### Scenario: Retrieve an item from the local Zotero API
- **WHEN** a caller requests an item by library identity and item key
- **THEN** the MCP returns the Zotero item in structured form from the local Zotero API

#### Scenario: Retrieve child items for a parent item
- **WHEN** a caller requests children for an item
- **THEN** the MCP returns notes and attachments associated with that parent item

### Requirement: Native search SHALL remain distinct from semantic search
The system SHALL treat Zotero-native metadata and full-text-oriented search as a capability distinct from semantic retrieval.

#### Scenario: Caller invokes a native Zotero search tool
- **WHEN** a caller performs a metadata or Zotero-native search
- **THEN** the MCP executes that request without consulting the semantic vector backend

#### Scenario: Caller needs semantic retrieval
- **WHEN** a caller requires semantic search behavior
- **THEN** the MCP directs the caller to the separate semantic-search capability rather than merging the two search modes

### Requirement: Read responses SHALL preserve Zotero version context
The system SHALL preserve relevant Zotero response versioning context needed by downstream write or synchronization flows.

#### Scenario: Read response includes version information
- **WHEN** a read operation returns a Zotero object or collection result with version headers or version fields
- **THEN** the MCP includes that version context in its structured response

### Requirement: Read-path integration validation SHALL be supported after the core read phase
The implementation SHALL support integration tests for the read-path behavior against a seeded Zotero read test collection managed by the dedicated tests workspace member so the phase can be verified through real end-to-end read operations.

#### Scenario: Run read-tagged integration tests
- **WHEN** the read-side Zotero core implementation is complete
- **THEN** the project can run read-focused integration tests through the chosen nextest-based integration suite and a corresponding `just` recipe against the dedicated Zotero test collection

### Requirement: Read fixtures SHALL be bootstrapped through a helper binary
The implementation SHALL provide a helper binary in the dedicated tests workspace member that manages the lifecycle of the seeded read fixtures used by integration tests.

#### Scenario: Bootstrap read fixtures
- **WHEN** a contributor runs `read-tests-bootstrap`
- **THEN** the helper binary creates or refreshes the seeded read test collection and the items needed by the read integration suite
- **AND** the binary logs the actions it performs
- **AND** the binary prints a reminder that the user must sync Zotero before running the read integration suite

#### Scenario: Cleanup read fixtures
- **WHEN** a contributor runs `read-tests-cleanup`
- **THEN** the helper binary removes the seeded read test collection and associated items
- **AND** the binary logs the cleanup actions it performs

### Requirement: Read integration suites SHALL fail clearly when bootstrap prerequisites are missing
The implementation SHALL make missing read bootstrap or missing post-bootstrap sync visible as an actionable test failure rather than a silent mismatch.

#### Scenario: Read suite runs before bootstrap or sync
- **WHEN** the read integration suite starts without the seeded fixtures being visible through the local API
- **THEN** the suite fails with a message that directs the contributor to run the bootstrap flow and sync Zotero before retrying
