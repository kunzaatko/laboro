## ADDED Requirements

### Requirement: The local stack SHALL be startable as a single compose topology
The system SHALL define a compose-managed local stack that provisions the services needed for semantic retrieval and indexing.

#### Scenario: Developer starts the local stack
- **WHEN** a developer launches the compose topology
- **THEN** the stack provisions the required services for Qdrant, the Rust MCP/indexing service, and the configured MinerU OCR service layer

### Requirement: The local stack SHALL define persistence and readiness behavior
The system SHALL define persistent storage and service-readiness expectations for the local multi-service stack.

#### Scenario: Restart the local stack
- **WHEN** the compose-managed services restart
- **THEN** persisted vector data and other declared state survive according to the configured volume strategy

#### Scenario: Service dependencies are not ready
- **WHEN** a dependent service is unavailable during stack startup
- **THEN** the stack exposes health or readiness signals that identify the dependency problem

### Requirement: The local stack SHALL centralize shared environment contracts
The system SHALL define shared configuration values for service endpoints, collection names, and embedding-related settings in one compose-aligned environment contract.

Zotero-related values supplied by this contract SHALL configure the Rust
service's bounded Zotero capability only. The compose topology SHALL NOT own or
duplicate Zotero client construction, verification, local/remote backend
selection, retry/rate-limit policy, or generated SDK access.

#### Scenario: Shared configuration is updated
- **WHEN** a collection name or service endpoint changes for the stack
- **THEN** the compose-managed services consume the updated shared contract instead of relying on per-service hidden defaults

### Requirement: The compose stack SHALL support smoke validation after each infrastructure phase
The local stack definition SHALL support smoke-style validation of service readiness, shared configuration alignment, and basic cross-service reachability after each infrastructure phase is implemented.

#### Scenario: Run compose smoke validation
- **WHEN** the compose topology and readiness contract are implemented for a phase
- **THEN** the project can run smoke validation that confirms the required services start, expose readiness signals, and share the configured environment contract
