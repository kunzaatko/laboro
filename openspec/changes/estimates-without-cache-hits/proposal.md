## Why

Enrichment and embedding cache hits counted in the mean time per request or chunk as done in no time. When the first documents come from the caches, the time left looks far shorter than the requests still to come take.

## What Changes

- The mean working time per request or chunk counts only units done by requests. Cache hits still count as done.

## Impact

- `src/delivery/meter.rs`, `docs/indexing.md`.
- Spec: `semantic-index-sync`.
