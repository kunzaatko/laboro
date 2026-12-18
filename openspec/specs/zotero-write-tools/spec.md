# Zotero Write Tools Specification

## Purpose

Define the MCP write tools for Zotero mutations using the web API: `zotero_write_items`, `zotero_write_collections`, and `zotero_write_attachments`, for the active configured Zotero library. Write operations route through the Zotero web API (never the local API), support optimistic concurrency via expected-version preconditions, first-class partial updates, discriminated batch operation objects, and per-operation outcome and conflict reporting.

## Requirements

### Requirement: Metadata edits SHALL use the Zotero web API
The system SHALL route metadata-edit operations through the Zotero web API rather than the local Zotero API.

The v1 core write surface SHALL expose exactly three write tools for the active configured Zotero library: `zotero_write_items`, `zotero_write_collections`, and `zotero_write_attachments`.

These tools SHALL use the active configured library context and MUST NOT require per-call `library_id`, `library_type`, user IDs, or group IDs in their input schemas.

#### Scenario: Caller updates Zotero item metadata
- **WHEN** a caller submits an item-centric mutation through `zotero_write_items`
- **THEN** the MCP performs that write against the Zotero web API for the active configured library

#### Scenario: Caller updates collection metadata or hierarchy
- **WHEN** a caller submits a collection mutation through `zotero_write_collections`
- **THEN** the MCP performs that write against the Zotero web API rather than the local Zotero API

#### Scenario: Local API is available but a write is requested
- **WHEN** the local Zotero API is reachable and a caller requests any core write operation
- **THEN** the MCP still selects the web API write path

### Requirement: Metadata edits SHALL support optimistic concurrency controls
The system SHALL expose the write-precondition information required to perform safe Zotero updates, including version mismatch behavior.

Mutations of existing items, collections, and attachments SHALL require explicit expected-version information in the corresponding operation object. Create operations MAY accept a request-level expected library version when a library-wide precondition is required.

Successful writes SHALL return updated version context, and version mismatches SHALL return a structured conflict result that identifies the target object, the caller's expected version, the current server version when available, and retry guidance.

#### Scenario: Caller supplies an expected version for an update
- **WHEN** the caller includes the required write precondition for a mutation of an existing Zotero object
- **THEN** the MCP forwards that precondition and reports the resulting updated version context on success

#### Scenario: Version mismatch occurs during an update
- **WHEN** the Zotero web API rejects a mutation because the target changed since the supplied expected version
- **THEN** the MCP returns a structured conflict response that indicates the update must be retried with fresh version information

#### Scenario: Caller creates objects with a library-wide precondition
- **WHEN** a caller requests one or more create operations and also supplies an expected library version
- **THEN** the MCP applies that create-time precondition to the write request rather than ignoring it

### Requirement: Partial-update semantics SHALL be first-class
The system SHALL provide a partial metadata update flow that modifies only the fields explicitly supplied by the caller.

`zotero_write_items` SHALL support partial item-centric changes for metadata fields, notes, tags, relations, and collection membership without requiring the caller to resend an entire Zotero item representation.

`zotero_write_collections` SHALL support targeted changes such as renaming or reparenting without requiring full collection replacement.

#### Scenario: Partial item update modifies one field
- **WHEN** a caller requests a partial metadata update for a subset of item fields
- **THEN** the MCP updates only those fields and does not require the caller to resend the entire item representation

#### Scenario: Partial collection update changes only hierarchy
- **WHEN** a caller requests a collection reparenting or rename operation
- **THEN** the MCP changes only that targeted collection state rather than replacing the full collection record

### Requirement: Write-tool inputs SHALL use discriminated batch operation objects
The system SHALL define write-tool input schemas as batches of explicit discriminated operations rather than as endpoint-shaped request bodies.

Each write operation object SHALL contain an explicit `op` discriminator and the minimum required fields for that mutation. Tool-level request objects MAY include batch options such as `atomic`, `dry_run`, and create-time preconditions.

`zotero_write_items`, `zotero_write_collections`, and `zotero_write_attachments` SHALL each accept exactly these top-level request fields:

- `operations`
- `options`

`operations` SHALL be a required array.

#### Scenario: Caller submits multiple item mutations
- **WHEN** a caller needs to create, patch, and trash Zotero items in one logical request
- **THEN** `zotero_write_items` accepts an ordered `operations[]` array with explicit operation discriminators rather than multiple unrelated tool calls or a free-form patch document

#### Scenario: Caller submits multiple collection mutations
- **WHEN** a caller needs to create and reparent collections in one logical request
- **THEN** `zotero_write_collections` accepts an ordered `operations[]` array with explicit operation discriminators

### Requirement: Each write tool SHALL define concrete operation fields
The system SHALL define the concrete operation shapes for each write tool as part of the stable MCP contract.

`zotero_write_items` SHALL support exactly these v1 operation discriminators:

- `create_item`
- `patch_item`
- `trash_item`
- `create_note`
- `patch_note`
- `update_tags`
- `update_relations`
- `update_collections`

The v1 `zotero_write_items` operation contract SHALL support at least these fields:

- `create_item.item`
- `patch_item.item_key`
- `patch_item.expected_version`
- `patch_item.changes.fields`
- `trash_item.item_key`
- `trash_item.expected_version`
- `create_note.parent_item_key`
- `create_note.note_html`
- `patch_note.note_key`
- `patch_note.expected_version`
- `patch_note.note_html`
- `update_tags.item_key`
- `update_tags.expected_version`
- `update_tags.add`
- `update_tags.remove`
- `update_tags.set`
- `update_relations.item_key`
- `update_relations.expected_version`
- `update_relations.add`
- `update_relations.remove`
- `update_collections.item_key`
- `update_collections.expected_version`
- `update_collections.add`
- `update_collections.remove`
- `update_collections.set`

`zotero_write_collections` SHALL support exactly these v1 operation discriminators:

- `create_collection`
- `rename_collection`
- `reparent_collection`
- `trash_collection`

The v1 `zotero_write_collections` operation contract SHALL support at least these fields:

- `create_collection.name`
- `create_collection.parent_collection_key`
- `rename_collection.collection_key`
- `rename_collection.expected_version`
- `rename_collection.name`
- `reparent_collection.collection_key`
- `reparent_collection.expected_version`
- `reparent_collection.parent_collection_key`
- `trash_collection.collection_key`
- `trash_collection.expected_version`

`zotero_write_attachments` SHALL support exactly these v1 operation discriminators:

- `attach_file`
- `replace_file`
- `trash_attachment`

The v1 `zotero_write_attachments` operation contract SHALL support at least these fields:

- `attach_file.parent_item_key`
- `attach_file.file_path`
- `attach_file.title`
- `replace_file.attachment_key`
- `replace_file.expected_version`
- `replace_file.file_path`
- `trash_attachment.attachment_key`
- `trash_attachment.expected_version`

`options` SHALL support at least:

- `atomic`
- `dry_run`
- `expected_library_version`

When both `set` and incremental `add` or `remove` fields are present for the same logical mutation, the MCP SHALL reject the request as invalid rather than guessing precedence.

#### Scenario: Caller validates an item batch request
- **WHEN** a caller submits `zotero_write_items`
- **THEN** the MCP validates each operation against the allowed discriminator and required concrete fields for that operation

#### Scenario: Caller mixes set and incremental tag semantics
- **WHEN** a caller submits `update_tags` with both `set` and `add` or `remove`
- **THEN** the MCP rejects the request as invalid instead of inferring which behavior the caller intended

### Requirement: Write outputs SHALL report per-operation outcomes and conflicts
The system SHALL return structured mutation outcomes for each requested operation rather than only a single top-level success string.

At minimum, successful and partially successful write responses SHALL include a text summary, structured per-operation results, relevant updated version context, warnings, and partial-failure details for operations that did not succeed.

Every write-tool structured result SHALL include at least:

- `summary`
- `context`
- `results`
- `warnings`
- `partial_failures`

`context` SHALL include at least:

- `library.type`
- `library.id`
- `source`
- `library_version` when available

Each element of `results` SHALL include at least:

- `op`
- `status`
- the primary target key for that operation when one exists

When an operation succeeds, its result SHALL include `new_version` when Zotero provides updated version information.

When an operation conflicts, its result SHALL include at least:

- `expected_version`
- `server_version` when available
- `message`
- `retryable`

#### Scenario: Batch write partially succeeds
- **WHEN** a write request contains multiple operations and at least one succeeds while another conflicts or fails validation
- **THEN** the MCP returns the individual outcome for each operation and does not collapse the batch into an opaque success or failure message

#### Scenario: Caller receives a conflict outcome
- **WHEN** one operation in a batch fails because the expected version is stale
- **THEN** that operation's structured result carries the expected version, server version when available, and retry guidance alongside the successful results of the other operations

### Requirement: Attachment writes SHALL be first-class
The system SHALL provide `zotero_write_attachments` as a first-class write tool for attachment/file workflows.

The tool SHALL support explicit attachment-oriented operations that cover adding a file-backed attachment, replacing attachment file content or metadata where supported, and trashing an attachment.

For v1, file-backed attachment operations SHALL accept a host-local absolute `file_path` and SHALL NOT require the caller to provide raw Zotero upload protocol details as tool parameters.

#### Scenario: Caller adds a file-backed attachment
- **WHEN** a caller submits an `attach_file` operation for a Zotero item
- **THEN** the MCP orchestrates the required Zotero web API attachment-write workflow behind the `zotero_write_attachments` tool and returns a normalized attachment-write result

#### Scenario: Caller deletes an attachment
- **WHEN** a caller submits a trash operation for an attachment
- **THEN** the MCP performs that attachment deletion through the web API write path and returns the resulting write outcome with version context

### Requirement: Metadata-translation tools SHALL write local-first
Besides the three core write tools, `zotero_lookup_identifier` (with `add: true`) and `zotero_enrich_items` (with `apply: true`) SHALL write to the active configured library without per-call library or backend parameters: through Zotero's local API when it is available and authorised, otherwise through the web API, as the metadata-translation capability specifies. Without those toggles they SHALL NOT write. The three core write tools keep writing through the web API.

#### Scenario: An identifier is added while Zotero 10 runs
- **WHEN** a caller adds an identifier with `zotero_lookup_identifier` and `add: true`, and the local API supports writes and is authorised
- **THEN** the item is created through the local API for the active configured library and `context.source` is `local-api`

#### Scenario: An identifier is added without a local API
- **WHEN** a caller adds an identifier with `add: true` and Zotero is not running
- **THEN** the item is created through the Zotero web API and `context.source` is `web-api`
