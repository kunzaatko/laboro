## Why

During a large `index sync`, the enrichment and embedding bars counted and timed only the units already queued, i.e. the documents in flight. Their time left ignored every document not chunked yet, so it read minutes for a run of hours.

## What Changes

- The enrichment and embedding bars count and time the whole run's work in their stage: the units queued, plus the units expected from documents not chunked yet (their pages times the units per page measured so far).
- An expected total is marked `≈` (`4/≈40 requests`) until every document's units are known.
- Enrichment units count as final once a document queues them, so the units per page are known after the first enriched document.

## Impact

- `src/delivery/meter.rs`, `src/delivery/output.rs`.
- Spec: `semantic-index-sync`.
