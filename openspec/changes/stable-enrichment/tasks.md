## 1. Placement and windows

- [x] 1.1 Count mentions per paragraph in body text; move singly mentioned figures and tables after their paragraph
- [x] 1.2 Keep paragraph and element in one chunk when they fit `max_chars`
- [x] 1.3 Build element and context windows from the section's blocks; bump `CHUNKER_VERSION`

## 2. Context regions

- [x] 2.1 `region_chars` on `[enrichment.context]` (default 3,200), sample and docs
- [x] 2.2 One note per region; a chunk takes its majority region's note; bump the context prompt version

## 3. Migration

- [x] 3.1 Move the old placement and prompt builders into one module
- [x] 3.2 `laboro index migrate` with selectors, `--dry-run`, the lock and counts
- [x] 3.3 Remove the legacy enrichment and embedding key adoption

## 4. Checks

- [x] 4.1 Tests: placement, unbreakable pairs, regions, chunk-size independence on the fixtures, migration copies
- [x] 4.2 Docs: chunking, enrichment, the migration step

## Status estimate

- [x] `index status` checks PDFs with a cached MinerU result against the enrichment and embedding caches and estimates only what they lack
- [x] Enrichment usage records its request count, so rates per request are exact
