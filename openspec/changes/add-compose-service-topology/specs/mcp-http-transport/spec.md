## ADDED Requirements

### Requirement: The Rust MCP server SHALL support HTTP transport within the service topology
The system SHALL expose the Rust MCP server over HTTP transport for compose-managed operation.

#### Scenario: Stack starts the Rust MCP service
- **WHEN** the compose topology starts the Rust MCP server
- **THEN** the server exposes an HTTP transport endpoint suitable for use by other services in the stack

### Requirement: HTTP transport SHALL provide readiness visibility
The system SHALL make it possible to determine whether the MCP HTTP service is ready to accept requests.

#### Scenario: Dependent service checks MCP availability
- **WHEN** another service in the topology verifies MCP availability
- **THEN** the stack provides a readiness or health signal that indicates whether the HTTP transport endpoint is usable

### Requirement: Initial HTTP transport deployment SHALL be internal by default
The system SHALL define the initial HTTP transport deployment for internal compose-network use rather than public exposure by default.

#### Scenario: Default local deployment
- **WHEN** a developer runs the default compose topology
- **THEN** the MCP HTTP endpoint is intended for internal stack communication unless an explicit later change expands its exposure model

### Requirement: MCP HTTP transport SHALL participate in compose smoke verification
The compose-managed HTTP deployment SHALL be testable through smoke checks that verify endpoint reachability and readiness for dependent services.

#### Scenario: Verify MCP HTTP transport in the stack
- **WHEN** the compose-managed stack is running
- **THEN** the project can run smoke validation that confirms the MCP HTTP endpoint is reachable and reported as ready before dependent flows proceed
