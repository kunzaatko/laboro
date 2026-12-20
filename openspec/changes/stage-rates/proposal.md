## Why

The stage bars show what is done and how long is left, but not how fast each service works or what it has cost so far, which is what tells whether a remote MinerU, model or embedding endpoint is the bottleneck.

## What Changes

- Each stage bar (extract, enrich, embed, and the targets of `eval`, `item add` and `item enrich`) shows its average rate after its counts: units done by work over the span from the stage's first unit's start to its latest unit's end, in units per second, minute or hour (`12.3/s`, `6.5/min`).
- Cache hits and idle time after the latest unit do not count.
- After the rate, a bar whose stage sends model requests (enrich, embed, and `eval`'s queries) shows what they cost so far, priced from the configuration: `$0.013`, `≥ $0.013` when some requests have no price, `unpriced` when none has.

## Impact

- `src/delivery/meter.rs`, `src/delivery/output.rs`, `docs/indexing.md`.
- Spec: `semantic-index-sync`.
