## ADDED Requirements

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
The implementation SHALL support integration tests for the read-path behavior against a dedicated Zotero test collection so the phase can be verified through real end-to-end read operations.

#### Scenario: Run read-tagged integration tests
- **WHEN** the read-side Zotero core implementation is complete
- **THEN** the project can run read-focused integration tests through the chosen nextest-based integration suite and a corresponding `just` recipe against the dedicated Zotero test collection
