## 1. Planning

- [x] 1.1 `index rebuild` takes the arguments of `sync` and requires a selector (D1).
- [x] 1.2 Titles in the indexed state; `plan_rebuild` with the selection, the layout differences, the removal and the guard shared with `plan_deletions` (D1, D3).
- [x] 1.3 Dry runs carry `force` and `rebuild` (D6).

## 2. Run

- [x] 2.1 Rebuild reads and plans each collection, reports rows and warnings, refuses before writing, checks MinerU, then recreates or ensures the collections (D4, D5).
- [x] 2.2 In-place writes delete each selected attachment's points right before its upsert (D2).
- [x] 2.3 Rebuild hints name `--all` (`qdrant`, `status`, `sample.toml`).

## 3. Tests and docs

- [x] 3.1 Unit tests for `plan_rebuild`: kept, removed, refused, the `--all` guard, an incomplete listing, forgetting the selection.
- [x] 3.2 Live check against a throwaway collection: in-place rebuild of one item keeps the others' points; a changed layout refuses without `--force` and the dry run shows the removal.
- [x] 3.3 Docs: indexing (commands, rebuild, dry runs, lock), configuration; `ARCHITECTURE.md`.
