## Context

`run_index_rebuild` calls `sync_collection` with `SelectorUnion::new(&[], &[], true)`, and `sync::run` in `Mode::Write { rebuild: true }` checks MinerU, then `QdrantStore::recreate`s every selected collection and runs an unscoped sync into the empty collections. The rebuild has no dry run and no way to keep anything.

`sync` already has what a selective rebuild needs: the selectors and their usage error (`IndexScope`, `require_selection`), the per-index state read from Qdrant (`index_state`, `indexed_state`), the layout comparison (`VectorSchema::differences`, through `collection_status` and `ensure_collection`), the deletion guard of `sync --all` (`plan_deletions`, `DELETION_GUARD_MIN`) and the delete helpers.

## Decisions

### D1. Rebuild is sync with a rebuild plan per index

`index rebuild` takes `SyncArgs` (selectors, `--dry-run`, `--index`, `--force`), checks the selection like `sync` and runs `sync::run` with `rebuild` set in either mode (`Mode::DryRun { force, rebuild }`, `Mode::Write { …, force, rebuild }`). Instead of ensuring the collections first, a rebuild reads each one (`collection_status` against the configured `vector_schema`, then `indexed_state` when it exists) and plans it with the pure `plan_rebuild`:

| Collection | Plan | State used for classification |
|---|---|---|
| missing | `Create` | empty |
| layout matches | `InPlace` | the read state, with the selection's fingerprints forgotten |
| layout differs | `Recreate { differences, removed, refused }` | empty |

Forgetting the fingerprints of the selected attachments and items makes the existing classifier plan them as `reindex` (indexed now) or `index` (not yet), so the plan rows, the pipeline, the document plans and the summary need no rebuild branch. The selection is what the listing can re-index: the listed attachments that are not skipped, and the parent items that qualify for a document point (the same sets `sync --all` compares against).

### D2. In place: replace the selection, keep the rest

In an `InPlace` collection, each selected attachment's points are deleted (`delete_attachments`) right before its new points are upserted, inside the pipeline. A target that fails (extraction, enrichment, embedding) therefore keeps its old points, and points outside the selection are never touched. Document points of selected items are rewritten by upsert: their ID is unique per item and fingerprint, so the upsert replaces the point whole, and `delete_stale_documents` removes the others. With `--all`, the classifier's deletion checks apply as in `sync --all` (`plan_deletions` with `--force`), so attachments and items no longer in the library are deleted, and a large deletion is refused and counted without `--force` while the rest of the rebuild proceeds, exactly as `sync --all` does.

Alternative: delete the whole selection first, then index it. Rejected, because a failure (MinerU down halfway, an endpoint error) would leave the selected papers missing from search until the next run.

### D3. Recreation is guarded by what it removes

A `Recreate` collection loses every point outside the selection. `removed` holds the count of attachments (chunk points) and items (document points) indexed now and not in the selection, and the first five distinct titles from their payloads (`zotero.parent_item.title`, read with the indexed state). `refused` is decided without side effects:

- `--force`: never refused.
- Scoped (`--collection`, `--item`): refused when anything would be removed.
- `--all`: the removed attachments and items are those no longer in the library, so the guard of `sync --all` applies per kind: refused when the listing is incomplete and something would be removed, or when the removed count is more than `DELETION_GUARD_MIN` and more than half of the indexed count. The guard is the one `plan_deletions` uses (`exceeds_guard`), applied to the full removed set; unlike `plan_deletions`, an empty listing does not mean "delete nothing", because a recreation removes regardless.

Every `Recreate` with something to remove logs a warning naming the index, the counts and the titles. A refused write run logs the warnings of every index, then fails before any write (no MinerU check, no deletion, no collection change) with the hint to add `--force` or widen the selection; the error exits non-zero. A forced or allowed recreation proceeds and counts the removed attachments and items as deleted.

### D4. Plan rows

Rebuild prints one row per index before the targets, in dry and write runs: `+ create`, `~ rebuild` (in place) or `~ recreate` (with the layout differences), each naming the collection. Removals are log lines (`warning:`), as refused deletions of `sync` are; a refused dry run counts the removed attachments and items in `refused-deletions`, so it exits non-zero like a refused `sync --all --dry-run`. The rest of the output (target rows, document rows, totals, the summary table and usage log label `rebuild`) is that of `sync`. Rebuild has no JSON output, like `sync`.

### D5. Order of a write run

1. List the targets; read the collections and plan them (reads only).
2. Classify; report the notes and the rebuild rows and warnings; fail if any index is refused.
3. Check MinerU when a target needs extraction (it always does for a target without a cached result, since every selected target is re-indexed).
4. Recreate `Recreate` collections, ensure the others (`ensure_collection` creates a missing one and its payload indexes).
5. Run the pipeline and the deletions and document writes of `sync`.

The MinerU check of the old rebuild (before emptying the collections) is the general check of step 3, which now precedes every rebuild write.

### D6. `--dry-run --force`

Dry runs plan with the run's `--force`, so `sync --all --dry-run --force` lists the deletions that `sync --all --force` performs instead of reporting them as refused, and `rebuild --dry-run --force` shows a recreation as allowed.

## Risks / Trade-offs

- `laboro index rebuild --index NAME` without a selector is now a usage error. The hints (`sync`'s layout error, `index status`, `sample.toml`, docs) say `--all`.
- The indexed state now carries one title per attachment and item, read in the same scroll; this adds the title to the payload selector of every state read (`sync`, `status`).
- An in-place rebuild deletes and re-upserts one attachment at a time, so a search during the rebuild may miss that one attachment for a moment.
