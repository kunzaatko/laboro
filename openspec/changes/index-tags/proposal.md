## Why

Some items and attachments should stay out of the index, and there is no way to say so in Zotero. The index state of an item is visible only in `index status`, not where the user works, in Zotero.

## What Changes

- An exclusion tag (`[tags].exclude`, default `laboro-exclude`) keeps an item, or a single attachment, out of every index. Every sync removes the points of excluded items and attachments in its listing, like trashed ones.
- Optional state tags (`[tags].states = true`): laboro tags each item with its state per index, as `<state tag>:<index>` (e.g. `laboro-indexed:main`). The five states have configurable names (indexed, reindex, stale metadata, not indexed, failed). `index sync` writes them after the run; `index status --tag` writes the pending states without indexing.
- State tags are not part of the point payload, so tagging does not change any item's indexed metadata.

## Impact

- `src/config/{grammar,mod}.rs`, `src/config/sample.toml`, `src/semantic/{extract,sync,payload}.rs`, `src/delivery/{cli,status}.rs`, a new module for state tags.
- Writes to Zotero during `index sync` and `index status --tag` when state tags are on, through the configured write backend.
