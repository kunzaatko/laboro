## Why

Enrichment and embedding cache hits counted in the mean time per request or chunk as done in no time. When the first documents come from the caches, the time left looks far shorter than the requests still to come take.

A document's embedding total grew while it was embedded, because each vector queued its inputs only when it started.

## What Changes

- The mean working time per request or chunk counts only units done by requests. Cache hits still count as done.
- A document queues the inputs of every vector of every index at once, per endpoint, before its first embedding request. Its embedding total is final from then on, and counts in the units per page of the estimates.

## Impact

- `src/delivery/meter.rs`, `src/semantic/sync.rs`, `docs/indexing.md`.
- Spec: `semantic-index-sync`.
