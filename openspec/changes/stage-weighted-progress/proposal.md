## Why

While a document is indexed its pages stay at zero on the overall bar and jump to the full count only when every stage has finished, and the extraction bar counts a document's pages only when MinerU returns the result. On a long thesis the bar sits still for minutes and the time estimate is coarse, which matters most when a rented GPU is paid by the minute.

## What Changes

- The overall bar counts each document as its pages times its weighted progress through the stages, instead of all at once at the end.
- Stage weights come from the time per page each stage has taken so far in the run, starting from benchmark-based defaults.
- Within extraction, progress is estimated from the elapsed time and the measured seconds per page, held below 90% until the result arrives; MinerU's task status is used instead if it reports progress.
- Document lines in the extraction lane mark estimated pages (`12/30 pages (est.)`).

## Capabilities

### Modified Capabilities

- `semantic-index-sync`: page-weighted progress advances within documents.

## Impact

`src/delivery/output.rs` (the live progress state), `src/semantic/progress.rs` (events), possibly `src/semantic/mineru/client.rs` (a progress event while polling). Plain (non-terminal) output and JSON are unchanged.
