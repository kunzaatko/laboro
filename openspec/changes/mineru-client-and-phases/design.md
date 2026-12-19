## Context

MinerU 4.4.6 serves `/openapi.json` (OpenAPI 3.1.0, FastAPI). Progenitor 0.17, which already generates the Zotero client, reads only OpenAPI 3.0. A file's task detail reports `status` (`waiting-file`, `pending`, `running`, `completed`, `failed`, `canceled`), `bytes`, and once parsed `parse.duration_ms`; the task reports `created_at`, `started_at` and `finished_at` in whole seconds on the server's clock. Observed on the user's CPU server: a one-page task `pending` right after its upload, `started_at` when it began running, `finished_at − started_at` = 30 s and `duration_ms` = 29 819; the result ZIP is served with a `content-length`.

## Decisions

### D1. Vendored, converted spec; generated client

`openapi/mineru-api.json` is the server's document converted by `build_support/mineru_openapi.py`. `just mineru-openapi` fetches `/openapi.json` from the running server (`MINERU_HOST:MINERU_PORT`) and rewrites the file; builds never touch the network. The conversion is deterministic (same input, same bytes) and stops on any OpenAPI 3.1 construct it has no rule for. Its rules:

| Rule | Why |
|---|---|
| `openapi` → `3.0.3` | Progenitor's parser |
| `anyOf: [S, {type: null}]` → S + `nullable: true` (`allOf: [$ref]` for a reference); `type: [T, null]` likewise | 3.0 has no `null` type |
| `const: V` → `enum: [V]`, dropping `default: V` | 3.0 has no `const`; Typify rejects the one-value enum with a default |
| numeric `exclusiveMinimum`/`Maximum` → `minimum`/`maximum` + boolean flag (whole numbers for integers) | 3.0 form |
| `examples` → `example` (first) | 3.0 form |
| property schemas lose `title` | FastAPI titles every property after its name; Typify names inline types by title, so the six `Status` enums collapsed into one (`canceled` only). Untitled, they are named after type and property (`TaskFileDetailStatus`). |
| `additionalProperties: false` dropped | a newer server's extra fields must not break the client |
| `operationId` = snake-cased `summary` | `create_task` instead of `create_task_v1_tasks_post` |
| FastAPI's generic 422 `HTTPValidationError` responses dropped | Progenitor allows one error type per operation; the others are `ErrorResponse`. A 422 still arrives as an unexpected status with its body. |
| `GET /v1/files/{file_id}/content`: 200 is `application/zip` binary, the 302 is dropped | the server streams the ZIP but declares JSON; the cloud-mode redirect is never followed |

`build_support/mineru.rs` generates `OUT_DIR/mineru.rs` (builder interface, merged tags), included privately in `semantic::mineru::client`.

### D2. Same origin through the generated client, other origins by hand

The generated client gets a `reqwest` client without redirects whose default `Authorization: Bearer` header is marked sensitive, so the key only ever goes to the configured base URL. Upload and result URLs from the server are resolved against the base; when one is on the configured origin, under its path, and matches `v1/tasks/{task_id}/uploads/{file_id}` or `v1/files/{file_id}/content`, the ids are parsed out and the generated operation is called. Any other URL (object storage, a CDN) goes through a minimal hand-written request on a second client without the key. An upload whose instructions list a header other than `Content-Type: application/octet-stream` also takes the hand-written path (on the same origin with the key), since the generated operation cannot add headers.

Error mapping: an `ErrorResponse` (typed or in the body of an unexpected status) becomes `Api { code, message }`; other unexpected statuses become `UnexpectedStatus` with the first 200 characters of the body.

### D3. Phases

The client reports `Progress::mineru(id, event)` events, in order: `Uploading { bytes }` and `Uploaded` around the PUT (none when the server already has the file), `Queued` when a poll finds the file `pending` or `waiting-file` after the upload, `Parsing` when it finds it `running`, `Parsed { took, span }` when it is `completed`, `Downloading { bytes }` (the response's `content-length`) and `Downloaded { bytes }`. Status events are sent on change only. The item line shows `queued` from the moment Laboro takes the document until the upload starts and while MinerU queues it, `uploading`, `extracting` while MinerU parses it, and `downloading`. `Progress::parsing` is replaced by these events.

`took` is `parse.duration_ms`, else `finished_at − started_at`; `span` is `started_at`..`finished_at` in seconds on the server's clock. Without either, the meter falls back to what it observed: the first poll seeing `running` to the poll seeing `completed`.

### D4. Measurements and rates

Per document the meter keeps the upload (bytes, start, end), the processing (pages, `took`, `span`, and the local instants of its first `running` and of `Parsed`) and the download (bytes, start, end). Rates come from the totals over finished measurements, recomputed at every redraw so that a corrected page count applies at once:

- **Upload:** uploaded bytes ÷ the union of the upload intervals (bytes per second).
- **Processing:** the server's busy time is the union of the processing spans (server clock when every processed document has one, else the local spans `Parsed − took`..`Parsed`). Seconds per page = busy time ÷ pages processed. For a server that parses one document at a time this is the mean seconds per page; for one that parses several at once it is the throughput, because overlapping documents count once. The server's parallelism `c` = Σ `took` ÷ busy time (at least 1) converts between the two: one document alone takes pages × seconds per page × `c`.
- **Download:** downloaded bytes ÷ the union of the download intervals, and result bytes per page = downloaded bytes ÷ their documents' pages (the result size is not known before the download).

A document whose PDF size is unknown is weighed with the uploaded bytes per page. `[mineru].concurrency` is not used: it bounds what Laboro sends, not what the server parses at once. The union is the measurement-only way to see the server's parallelism; per-document durations alone would count a parallel server's overlapping work several times.

### D5. The extraction timeline

For the documents still to extract:

- `upload` = the bytes still to send ÷ the upload rate, less what running uploads have sent at that rate;
- `first` = the shortest remaining upload, or 0 when MinerU already holds a document it has not parsed;
- `processing` = pages not yet parsed × seconds per page, less, for each document being parsed, its time running ÷ `c`. A document parsing longer than its pages measure makes the estimate unknown until it ends (*revised after the live run:* capping it showed `≈ 0.0s left` for minutes);
- `last_processing` = the mean pages of the documents not yet uploaded × seconds per page × `c`, 0 when all are uploaded;
- `downloads` = the result bytes still to come ÷ the download rate, and `last_download` the mean of the documents not yet parsed.

Processing ends at max(`upload` + `last_processing`, `first` + `processing`); extraction ends at max(processing end + `last_download`, `downloads`). That is the pipeline rule of the other stages applied to upload → processing → download: processing is normally the bottleneck, the first upload delays its start and the last download follows its end. A phase with work left and no finished measurement makes the estimate unknown (the wave and `no estimate yet`), so the first estimate appears once a document has been downloaded. The extraction end is the extract bar's time left and the start of the enrichment and embedding pipeline in `sync` and `rebuild`.

### D6. One stage, one row

When a run has one stage (`index extract`, `index eval`, the lookups of `item enrich` and `item add`), it shows one row: the stage bar with its counts, the elapsed time and the time left (`extract [===>   ]  120/400 pages  1m 12s elapsed, 4m 05s left`), or a wave and `no estimate yet`. A run of one document keeps its item line and the elapsed time.

### D7. Polling

The first poll waits `[mineru].poll_interval_ms`; each poll that finds the file in the same status multiplies the interval by 1.5 up to 4 s (or the configured interval, if larger); a change resets it. A document's phase is therefore shown at most 4 s late, and a long parse is polled every 4 s instead of every second. Each poll is a `trace` event; retried transport errors stay at `debug`.

### D8. Server concurrency

`mineru-api --concurrency N` (default 1) is the number of parse jobs the server runs at once. `just mineru-serve tier concurrency` and `just services-up tier concurrency` pass it. The configuration docs, the sample configuration and the indexing docs' Concurrency section state that `[mineru].concurrency` only bounds Laboro's tasks in flight and should be at least the server's concurrency (one more keeps the next upload ready).

### D9. A dead server ends the run

A request that gets no answer (refused, dropped, timed out, or a response cut off, D10) is sent again after 4 s. The client counts such failures in a row in one atomic counter shared by every document of the run; any answer from the server resets it, an error status included, since the server is evidently there. At 15 the server counts as gone: the failing request and every later one fail with `MineruError::Gone` ("MinerU at URL stopped answering after 15 attempts") without contacting the server, so the documents in flight and those not yet started fail at once and the command exits non-zero, as for any failed attachment. Documents already extracted continue (in `sync`, to Qdrant). Before, every waiting document polled a dead server until its own 30-minute deadline.

15 × 4 s is a minute of a server refusing connections with one document in flight, 30 s with two (the default `[mineru].concurrency`), since each counts its own failures into the one counter; a short restart or a dropped keep-alive connection is well below. A server that accepts connections but never answers fails each request only after the per-request timeout (120 s), so it takes about half an hour. The threshold is a constant: there is no case yet for configuring it.

### D10. A response cut off is retried

A status or result body that ends early (reqwest's body and decode errors, "error decoding response body") is the same failure as a dropped connection and takes the same retry path (D9); a download starts again from the beginning. Task creation and uploads also go through it: a lost answer to a create leaves at most an orphan task waiting for its upload, which MinerU expires.

### D11. A parse timeout per page, from when parsing starts

`[mineru].timeout_seconds` (1800 s from submission) is replaced by `parse_timeout = { per_page = 120, minimum = 600 }` (seconds). The deadline is `max(minimum, per_page × pages)` and starts at the first poll that finds the file `running`; queueing behind other documents does not count (a dead server while queued is D9's), and a file never seen running has no deadline. The pages are the weighed page count the progress display uses (the PDF's, else the estimate from its size). A parse past its deadline is cancelled (`POST /v1/tasks/{id}/cancel`, errors ignored) and fails the attachment with a timeout naming the key. Uploads, polls and downloads have a 120 s per-request timeout, like the other HTTP clients.

Defaults: a CPU server measured about 8.6 s per text page; scanned pages with OCR and a CPU shared by `--concurrency` parses run several times slower. 120 s per page leaves more than ten times the measured rate, so a slow but working parse is not lost (a lost parse of a long document costs more than waiting on a stuck one); the 600 s minimum covers a cold server loading its models for a short document. On a GPU server both can be lowered to catch a stuck parse sooner. The old key is not migrated (one user; the configuration is strict, so it fails to load naming the unknown key).

## Risks

- Typify enums reject statuses a later MinerU adds; refreshing the spec with the server version (D1) is the remedy, and an unknown status fails the attachment with a protocol error naming it.
- Server timestamps have one-second resolution; spans of very short documents carry that error.
