## Why

A stage bar looks the same whether its service is busy or the stage is waiting for attachments from the stage before it, so an idle GPU server or endpoint is not visible.

## What Changes

- Each stage bar starts with a mark: a spinner while some of its units are queued or in flight, `·` while it waits for attachments to reach it, `✓` once no attachment has work left for it.

## Impact

- `src/delivery/meter.rs`, `src/delivery/output.rs`, `docs/indexing.md`.
