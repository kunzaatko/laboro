## Why

A stage that finishes while others still run keeps its bar but loses its time column, so the run no longer shows how long that stage took.

## What Changes

- A finished stage bar ends with `took {duration}`, from its first unit's start to its last unit's end, where the time left was.
- Its rate column keeps the stage's average rate over that span.

## Impact

- `src/delivery/meter.rs`, `src/delivery/output.rs`, `docs/indexing.md`.
