## Why

Sync rows had different layouts: result rows had no action or index column, skip rows had no title, deletions of untitled points left the title column empty, and a dry run did not say why an attachment would be re-indexed.

## What Changes

- Every sync row (plan, result, skip, delete) shows the action, the index, the title or `(untitled)`, the key and the detail in the same columns.
- `reindex` and `update-metadata` plan rows say why, as far as the stored points tell.
- The enrichment and embedding cache keys are documented as they are: by model name (or `cache_as`), not URL.

## Impact

`src/semantic/sync.rs`; `docs/indexing.md`, `docs/chunking.md`, `docs/configuration.md`. No payload or fingerprint change.
