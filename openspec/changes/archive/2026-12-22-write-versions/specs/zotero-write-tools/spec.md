## ADDED Requirements

### Requirement: Laboro SHALL supply the versions of written objects
Write tools SHALL take no versions. Laboro SHALL read each existing object's current version from the backend that writes and write against it; creates SHALL carry no library precondition. Successful writes SHALL return the new version and `context.source`; an object that changed between that read and the write SHALL return a conflict naming the object, with retry guidance.

#### Scenario: An agent patches an item it read earlier
- **WHEN** an agent patches an item that changed since the agent read it
- **THEN** Laboro writes against the item's current version in the writing backend and the patch succeeds

#### Scenario: The item changes during the write
- **WHEN** the writing backend rejects a mutation because the object changed after Laboro read its version
- **THEN** that operation's result is a conflict that tells the agent to retry, and nothing is retried through the other backend

## REMOVED Requirements

### Requirement: Metadata edits SHALL support optimistic concurrency controls
**Reason**: Agents could not supply versions reliably: they differ between the local and web APIs and change after every write.
**Migration**: Drop `expected_version` and `expected_library_version` from write calls; Laboro reads current versions itself.

## MODIFIED Requirements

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
- `patch_item.changes.fields`
- `trash_item.item_key`
- `create_note.parent_item_key`
- `create_note.note_html`
- `patch_note.note_key`
- `patch_note.note_html`
- `update_tags.item_key`
- `update_tags.add`
- `update_tags.remove`
- `update_tags.set`
- `update_relations.item_key`
- `update_relations.add`
- `update_relations.remove`
- `update_collections.item_key`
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
- `rename_collection.name`
- `reparent_collection.collection_key`
- `reparent_collection.parent_collection_key`
- `trash_collection.collection_key`

`zotero_write_attachments` SHALL support exactly these v1 operation discriminators:

- `attach_file`
- `replace_file`
- `trash_attachment`

The v1 `zotero_write_attachments` operation contract SHALL support at least these fields:

- `attach_file.parent_item_key`
- `attach_file.file_path`
- `attach_file.title`
- `replace_file.attachment_key`
- `replace_file.file_path`
- `trash_attachment.attachment_key`

`options` SHALL support at least:

- `atomic`
- `dry_run`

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

- `message`
- `retryable`

#### Scenario: Batch write partially succeeds
- **WHEN** a write request contains multiple operations and at least one succeeds while another conflicts or fails validation
- **THEN** the MCP returns the individual outcome for each operation and does not collapse the batch into an opaque success or failure message

#### Scenario: Caller receives a conflict outcome
- **WHEN** one operation in a batch conflicts because its object changed while it was written
- **THEN** that operation's structured result carries retry guidance alongside the successful results of the other operations
