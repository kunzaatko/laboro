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

### Requirement: Trash operations SHALL move items to Zotero's trash
`trash_item` and `trash_attachment` SHALL move the item to Zotero's trash by setting `deleted` to `1` with a versioned partial update, so the user can restore it from Zotero; they SHALL NOT delete the item permanently. `trash_collection` deletes the collection, as Zotero offers no collection trash through its APIs.

#### Scenario: Caller trashes an item
- **WHEN** a caller submits `trash_item` with the item's current version
- **THEN** the item is in Zotero's trash with a new version, it can be restored in Zotero, and the outcome reports that version

#### Scenario: Caller trashes an item with a stale version
- **WHEN** a caller submits `trash_item` with a version older than the item's
- **THEN** the item is not trashed and the outcome is a conflict with the current version

## MODIFIED Requirements

### Requirement: Attachment writes SHALL be first-class
The system SHALL provide `zotero_write_attachments` as a first-class write tool for attachment/file workflows.

The tool SHALL support explicit attachment-oriented operations that cover adding a file-backed attachment, replacing attachment file content or metadata where supported, and trashing an attachment.

For v1, file-backed attachment operations SHALL accept a host-local absolute `file_path` and SHALL NOT require the caller to provide raw Zotero upload protocol details as tool parameters.

#### Scenario: Caller adds a file-backed attachment
- **WHEN** a caller submits an `attach_file` operation for a Zotero item
- **THEN** the MCP orchestrates the attachment-write workflow through the selected write backend behind the `zotero_write_attachments` tool and returns a normalized attachment-write result

#### Scenario: Caller deletes an attachment
- **WHEN** a caller submits a trash operation for an attachment
- **THEN** the MCP moves the attachment to Zotero's trash through the selected write backend and returns the resulting write outcome with version context

### Requirement: Metadata-translation tools SHALL write local-first
Besides the three core write tools, `zotero_lookup_identifier` (with `add: true`) and `zotero_enrich_items` (with `apply: true`) SHALL write to the active configured library without per-call library or backend parameters, through the write backend the driver selects for every write. Without those toggles they SHALL NOT write.

#### Scenario: An identifier is added while Zotero 10 runs
- **WHEN** a caller adds an identifier with `zotero_lookup_identifier` and `add: true`, and the local API supports writes and is authorised
- **THEN** the item is created through the local API for the active configured library and `context.source` is `local-api`

#### Scenario: An identifier is added without a local API
- **WHEN** a caller adds an identifier with `add: true` and Zotero is not running
- **THEN** the item is created through the Zotero web API and `context.source` is `web-api`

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
