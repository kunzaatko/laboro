## ADDED Requirements

### Requirement: Metadata edits SHALL use the selected write backend
The system SHALL route metadata-edit operations through the shared write-service selection: the local Zotero API when it is write-capable and authorised, otherwise the Zotero web API.

The core write tools `zotero_write_items`, `zotero_write_collections` and `zotero_write_attachments` SHALL write to the active configured library without per-call library parameters.

#### Scenario: Caller updates Zotero item metadata with Zotero running
- **WHEN** a caller submits an item-centric mutation through `zotero_write_items` and the local API is write-capable and authorised
- **THEN** the write goes through the local API and the result reports `context.source` as `local-api`

#### Scenario: Caller updates collection metadata without Zotero running
- **WHEN** a caller submits a collection mutation through `zotero_write_collections` and the local API is unreachable
- **THEN** the write goes through the Zotero web API and the result reports `context.source` as `web-api`

### Requirement: The write backend SHALL be overridable only by the user
The CLI's writing commands SHALL accept `--write-backend` (`auto`, `local` or `web`), and `laboro mcp` SHALL accept it for the whole server session; it overrides `[zotero].write_backend`. MCP tools SHALL NOT accept a backend parameter. An error for a denied local authorisation SHALL name the override that selects the web API.

#### Scenario: The user denied local writes but wants the web API
- **WHEN** the user runs `laboro item enrich --all --apply --write-backend web` while Zotero is running
- **THEN** the writes go through the web API and the results report `context.source` as `web-api`

#### Scenario: An MCP server started for web writes
- **WHEN** the MCP client starts `laboro mcp --write-backend web` and a caller invokes `zotero_write_items`
- **THEN** the write goes through the web API, and the tool's input schema has no backend parameter

#### Scenario: Denied local authorisation
- **WHEN** a write with the backend `auto` is denied in Zotero's dialog
- **THEN** the error says local writes were denied and names `--write-backend web` and `[zotero].write_backend`

## MODIFIED Requirements

### Requirement: Metadata edits SHALL support optimistic concurrency controls
Mutations of existing objects SHALL require an expected version, interpreted by the backend that writes (local and web versions are unrelated); creates MAY take an expected library version. Successful writes SHALL return the new version and `context.source`; mismatches SHALL return a conflict naming the object, the expected version, the writing backend's current version when available, and retry guidance.

#### Scenario: Caller supplies an expected version for an update
- **WHEN** the caller includes the required write precondition for a mutation of an existing Zotero object
- **THEN** the MCP forwards that precondition to the selected backend and reports the resulting updated version context and `context.source` on success

#### Scenario: Version mismatch occurs during an update
- **WHEN** the selected backend rejects a mutation because the target changed since the supplied expected version, or the version came from the other backend
- **THEN** the MCP returns a structured conflict response with the writing backend's current version that indicates the update must be retried with fresh version information

#### Scenario: Caller creates objects with a library-wide precondition
- **WHEN** a caller requests one or more create operations and also supplies an expected library version
- **THEN** the MCP applies that create-time precondition to the write request rather than ignoring it

## REMOVED Requirements

### Requirement: Metadata edits SHALL use the Zotero web API
**Reason**: Writes become local-first with web fallback.
**Migration**: Replaced by "Metadata edits SHALL use the selected write backend"; the tool names and inputs are unchanged.
