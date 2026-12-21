## Why

A real sync reported removed points only as `deleted=N` in its totals line, and dry runs listed only bare keys, so it was unclear what was removed and why. `index status` did not point to Qdrant's dashboard.

## What Changes

- Sync and rebuild print a `delete` row per removed attachment or document point, with its title, key and reason, in dry runs and real runs.
- `index status` shows the dashboard URL in its Qdrant section (and the JSON `dashboard` field).

## Impact

- `src/semantic/sync.rs`, `src/delivery/status.rs`, `docs/indexing.md`.
