## Why

- The MinerU client is hand-written although the server publishes an OpenAPI document (`/openapi.json`); its request and response shapes can drift from the server's.
- A document's extraction shows only `queued` or `extracting`. Uploading the PDF and downloading the result are invisible, and so is whether MinerU is still queueing it.
- The extraction estimate divides the mean seconds per page by `[mineru].concurrency`. That setting only limits how many tasks Laboro sends: a server started without its own `--concurrency` still parses one document at a time, so the estimate is off by the configured factor. Upload and download time are not counted at all.
- `index extract`, `item enrich` and `item add` have one stage, yet show a stage bar and an overall row that repeat each other. The overall row of `index extract` showed values that did not add up.
- The task status is polled every second for as long as a document parses, which fills MinerU's access log.
- The documentation does not say that the MinerU server needs its own concurrency setting.
- When the MinerU server dies, every waiting document retries connection errors until its own 30-minute deadline; a response cut off mid-transfer fails the document at once.
- `[mineru].timeout_seconds` (1800 s per PDF) counts from submission, so documents queued behind others on a one-at-a-time server use up their deadline waiting, and a long scanned PDF on a CPU server (about 8.6 s per page measured) cannot finish at all.

## What Changes

- **Generated client:** `openapi/mineru-api.json` is MinerU 4.4.6's `/openapi.json`, converted to OpenAPI 3.0 by a deterministic script (`just mineru-openapi` refreshes it from a running server). The build generates the client with Progenitor, like the Zotero client. Upload and result URLs on another origin keep a small hand-written path without the API key.
- **Phases:** each document's line shows `queued` (Laboro has not sent it yet, or MinerU queues it), `uploading`, `extracting` and `downloading`, from the server's file status and the client's own requests.
- **Estimates from measured phases:** upload (bytes per second), processing (seconds per page over the server's busy time) and download (bytes per second) are measured per document. The extraction time left is a timeline: the next upload, the server's remaining work, and the last download. No configured concurrency enters it; until a phase with work left has been measured, there is no estimate.
- **One stage, one row:** a run with a single stage shows that stage's bar with its counts, the elapsed time and the time left, without an overall row.
- **Polling:** the poll interval starts at `[mineru].poll_interval_ms` and backs off to 4 s while the file's status stays the same; each poll is logged at trace level only.
- **Server concurrency:** `just mineru-serve` and `just services-up` take the server's `--concurrency` (default 1); the docs and the sample configuration explain both settings.
- **A dead server ends the run:** a request without an answer, or with a response cut off, is retried; 15 in a row over the whole run end the extraction with one error, and the command exits non-zero.
- **BREAKING: per-page parse timeout:** `[mineru].timeout_seconds` is replaced by `parse_timeout = { per_page = 120, minimum = 600 }`. The deadline starts when MinerU starts parsing the document and scales with its pages; uploads, polls and downloads have a per-request timeout.

## Capabilities

### Modified Capabilities

- `mineru-service-provider`: generated client, phase reporting, poll back-off, server concurrency in the recipes.
- `semantic-index-sync`: extraction phases on the item lines, the extraction estimate, single-stage rows.
- `semantic-index-configuration`: `[mineru].parse_timeout` replaces `timeout_seconds`.

## Impact

`openapi/mineru-api.json`, `build_support/{mineru.rs,mineru_openapi.py,coordinator.rs}`, `src/semantic/mineru/{client,mod}.rs`, `src/semantic/{progress,extract,sync}.rs`, `src/delivery/{meter,output}.rs`, `src/config/{grammar,mod}.rs`, `justfile`, `docs/{indexing,configuration,items}.md`, `src/config/sample.toml`. One configuration key changes (`[mineru].timeout_seconds` → `parse_timeout`, no migration); no payload or fingerprint changes.
