## Why

The stage bars show what is done and how long is left, but not how fast each service works, which is what tells whether a remote MinerU, model or embedding endpoint is the bottleneck.

## What Changes

- Each stage bar (extract, enrich, embed, and the targets of `eval`, `item add` and `item enrich`) shows its average rate after its counts: units done by work over the span from the stage's first unit's start to its latest unit's end, in units per second, minute or hour (`12.3/s`, `6.5/min`).
- Cache hits and idle time after the latest unit do not count.

## Impact

- `src/delivery/meter.rs`, `src/delivery/output.rs`, `docs/indexing.md`.
- Spec: `semantic-index-sync`.
