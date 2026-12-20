## Why

`zotero_search_items` accepts options it ignores: `filters.has_attachments` is never sent, `filters.collection_keys` applies only its first key, and `include_trashed` is dropped when a collection is given. `zotero_list_tags` drops `prefix` when `collection_key` is set. An agent that sets them gets results that look filtered but are not.

## What Changes

- **BREAKING** `zotero_search_items`: `filters.collection_keys` becomes `filters.collection_key` (one key), and `filters.has_attachments` is removed: Zotero has no query parameter for either.
- `zotero_search_items` rejects `include_trashed` with `collection_key`, and `zotero_list_tags` rejects `prefix` with `collection_key`: Zotero's collection endpoints take neither.

## Capabilities

### Modified Capabilities
- `zotero-read-tools`: the search filters, and every accepted read option reaches Zotero.

## Impact

- `src/delivery/mcp/models.rs`, `src/delivery/mcp/tools.rs`, `src/zotero/contracts.rs`, `src/zotero/service.rs`; the tool-surface snapshots.
