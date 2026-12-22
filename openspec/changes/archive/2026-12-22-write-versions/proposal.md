## Why

Agents had to pass `expected_version` on every change to an existing object. Versions differ between the local and web APIs and change after every write, so agents got spurious conflicts. Laboro is used mostly on personal libraries, where concurrent writers are rare.

## What Changes

- **BREAKING** `expected_version` is removed from every operation of `zotero_write_items`, `zotero_write_collections` and `zotero_write_attachments`, and `expected_library_version` from their options. Laboro reads each object's current version from the writing backend and writes against it.
- Conflict outcomes carry only `message` and `retryable`; a conflict now means the object changed during the write.
- Index state tags keep writing against the version read at planning, so a tag edited in Zotero during a sync is not overwritten.
- The translation tools remind the agent to review the metadata before writing it.

## Impact

- `src/zotero/contracts.rs`, `src/zotero/service.rs` (batch runner, version reads), `src/delivery/mcp/` (descriptions, scope), `src/semantic/sync.rs`; tool-surface snapshots; write integration tests.
- One extra read per patch or trash of an existing object.
