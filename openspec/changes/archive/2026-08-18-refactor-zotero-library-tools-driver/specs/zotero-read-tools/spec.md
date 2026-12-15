## ADDED Requirements

### Requirement: Read tools SHALL prefer local reads and fall back to authenticated remote reads
The system SHALL route Zotero-native read tools through a shared read-service selection policy that selects one backend per request: it prefers a validated enabled local Zotero API path, otherwise selects an authenticated enabled web API path, and fails explicitly when neither usable path exists. It SHALL NOT retry an operation through the alternative backend after the selected backend returns an operation-level error.

The structured `context.source` field in every read-tool result SHALL identify the actual backend used for the completed request.

#### Scenario: Local API is available for a read request
- **WHEN** a caller invokes any Zotero-native read tool and the enabled local Zotero API has passed its health check
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`

#### Scenario: Local API is unavailable and authenticated remote access exists
- **WHEN** a caller invokes any Zotero-native read tool, no validated enabled local API path exists, and authenticated enabled remote access exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: No usable read backend exists
- **WHEN** a caller invokes any Zotero-native read tool and neither a validated enabled local API path nor an authenticated enabled remote API path is usable
- **THEN** the MCP returns an actionable internal error without a successful structured tool-result envelope instead of silently selecting an unauthenticated or unsupported path

#### Scenario: Selected local request fails
- **WHEN** a validated enabled local API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the local operation error and SHALL NOT retry that operation through the web API

#### Scenario: Selected remote request fails
- **WHEN** an authenticated enabled remote API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the remote operation error and SHALL NOT retry that operation through the local API

#### Scenario: Local transport is disabled
- **WHEN** local transport is disabled and an authenticated enabled remote API path exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: Remote transport is disabled
- **WHEN** remote transport is disabled and a validated enabled local API path exists
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`
