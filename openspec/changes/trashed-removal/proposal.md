## Why

Trashed items stayed in the index. Only `sync --all` removes points, and only by absence from the library listing, so a sync of a collection or an item never removed a trashed paper, and an `--all` run removed nothing when a listing was incomplete or the large-deletion guard refused.

## What Changes

- Every sync and rebuild lists Zotero's trash once (`/items/trash`, which includes the children of trashed parents) and removes the points of indexed attachments and items in it, or whose parent is, whatever the selection.
- These removals are planned as `delete … in trash` rows and are not subject to the absence guard or the incomplete-listing skip: being in the trash is evidence, not absence.
- `index status` counts them; a scoped status shows them as "to remove".

## Impact

- `src/zotero/indexing_service.rs`, `src/zotero/driver.rs` (trash listing), `src/semantic/extract.rs` (`ExtractPlan.trashed`), `src/semantic/qdrant.rs` (parent key per indexed attachment), `src/semantic/sync.rs`, `src/delivery/status.rs`.
- One more Zotero request per sync, status and extract plan.
