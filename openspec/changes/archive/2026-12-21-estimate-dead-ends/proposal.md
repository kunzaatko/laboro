## Why

Some runs never got an overall estimate: a stage answered only from the caches had no measured time per unit, an embedding endpoint whose first request failed had none either, and a parse running past its measure removed the extraction estimate until it finished.

## What Changes

- A stage answered only from the caches, with no request sent, is taken to need no time until a request is measured.
- An embedding endpoint not measured yet takes the embedding stage's time per chunk.
- An attachment parsing longer than its pages measure is counted as due now.

## Impact

- `src/delivery/meter.rs`, `docs/indexing.md`.
