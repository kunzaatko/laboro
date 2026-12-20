## Why

`laboro index rebuild` takes no selectors: it recreates every selected collection and syncs the whole library into it, as if `--all` were given. A user who keeps some items out of an index on purpose gets them added by every rebuild, and a rebuild meant for one paper (to rewrite its points after a fix) throws away and re-embeds the whole collection.

A collection only has to be recreated when its vector layout no longer matches the configuration (the case in which `sync` refuses and points to `rebuild`). Otherwise the selection's points can be replaced in place, and everything outside it stays as it is.

## What Changes

- **Selectors.** `index rebuild` takes the selectors of `sync` (`--collection`, `--item`, `--all`, at least one, with the same usage error), and `--dry-run`, `--force` and `--index`.
- **In place when possible.** Before writing, rebuild reads each selected index's collection. A missing collection is created and the selection indexed into it. A collection whose layout matches keeps its points outside the selection; the selected attachments' points are deleted and re-indexed, and the selected items' document points rewritten. `--all` also deletes the attachments and items no longer in the library, with the guard of `sync --all`.
- **Guarded recreation.** A collection whose layout differs must be recreated, which loses everything outside the selection. Rebuild lists what would go (the count of attachments and items, the first titles) and, without `--force`, refuses before writing anything, with the hint to add `--force` or widen the selection. With `--all`, the guard of `sync --all` decides instead: only a large share (more than half and more than 10) or an incomplete listing needs `--force`.
- **Dry run.** `rebuild --dry-run` prints the plan: per index whether the collection is created, rebuilt in place or recreated, what a recreation removes and whether it would be refused; plus the rows and totals of `sync --dry-run`. It takes no lock and contacts neither MinerU nor an embedding endpoint.
- **MinerU first.** The MinerU check for targets without a cached extraction still runs before anything is deleted or recreated.
- **Hints.** Messages that suggest a rebuild (`sync` on a mismatched collection, `index status`, the sample configuration) name `laboro index rebuild --all --index NAME`.
- `sync --dry-run --force` now plans deletions as `sync --force` performs them, instead of reporting them as refused.

## Capabilities

### Modified Capabilities

- `semantic-index-sync`: `rebuild` selectors and options, in-place rebuilds, the recreation guard, the rebuild dry run, the lock of rebuild dry runs, the rebuild hint.

## Impact

`src/delivery/cli.rs` (rebuild arguments), `src/semantic/sync.rs` (rebuild planning and writes), `src/semantic/qdrant.rs` (titles in the indexed state, hint), `src/delivery/status.rs` (hint), `src/config/sample.toml`, docs (indexing, configuration), `ARCHITECTURE.md`. A rebuild without selectors is now a usage error: scripts calling `laboro index rebuild --index NAME` add `--all`. No new dependency; payload and fingerprints are unchanged.
