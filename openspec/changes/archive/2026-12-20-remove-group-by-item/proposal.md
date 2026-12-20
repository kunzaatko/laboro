## Why

`group_by_item` returned at most one hit per Zotero item. It is not worth keeping:
- The `papers` profile answers "which papers are about X" with one document point per item.
- Passage profiles should return the best passages, even when several come from one paper; hiding them makes the answer worse.
- On fused profiles it was wrong: Qdrant's query groups fuse again for each group they add, with the points of earlier groups removed, so the ranking changed with the requested size (found by `hierarchical-points`, bead `ZoteroMCP-1w4`).
- No configuration in use sets it.

If one paper ever crowds a result list, a cap per item applied after reranking is the better tool; it is not added now.

## What Changes

- **BREAKING:** `[retrieval.NAME].group_by_item` is removed and fails loading as an unknown key.
- Searches no longer use Qdrant's query groups.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: retrieval profiles lose `group_by_item`.
- `semantic-search`: profiles compile to one plain query.

## Impact

- `src/config/` (grammar, profiles, sample), `src/semantic/{profiles,search,qdrant,docs}.rs`, `docs/search.md`.
