## Why

While a document is indexed its pages stay at zero on the overall bar and jump to the full count only when every stage has finished, and the extraction bar counts a document's pages only when MinerU returns the result. On a long thesis the bar sits still for minutes and the time estimate is coarse, which matters most when a rented GPU is paid by the minute.

## What Changes

- With several documents, the overall bar counts each document as its pages times its progress through the stages, weighted by the time per page each stage has taken in the run. Nothing is assumed before it is measured: a document in flight counts once each of its stages has been measured on some document, extraction counts when MinerU returns, and until something has completed the display says there is no time estimate yet.
- With one document, the page bars are replaced by a spinner naming its step and elapsed time (waiting for MinerU, parsing in MinerU, embedding 20/80, …).
- Extraction lane entries show how long MinerU has been parsing each document (`Thesis (~300 p) parsing 1m 12s`).

## Capabilities

### Modified Capabilities

- `semantic-index-sync`: page-weighted progress advances within documents.

## Impact

`src/delivery/output.rs` (the live progress state), `src/semantic/progress.rs` (events), possibly `src/semantic/mineru/client.rs` (a progress event while polling). Plain (non-terminal) output and JSON are unchanged.
