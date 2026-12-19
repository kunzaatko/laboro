# mineru-service-provider Specification

## Purpose

Define how Laboro uses MinerU to parse PDFs: as an HTTP client of a separately operated MinerU 4.x API server, with result ZIPs cached unchanged and documents read from their structured content.

## Requirements

### Requirement: MinerU SHALL be a separately operated API server
Laboro SHALL NOT start, supervise or install MinerU. It SHALL act as an HTTP client of a MinerU 4.x API server (`mineru-api`) at the configured `[mineru].url`. The repository SHALL provide developer recipes (`just mineru-serve`, `just services-up`) that run a pinned server and pass it the server's own concurrency (`--concurrency`, default 1).

#### Scenario: Server is not running
- **WHEN** a writing index command needs extraction and `GET {url}/v1/health` fails or does not report status `ok`
- **THEN** the command fails before processing any attachment, with an error naming the URL and pointing at `just mineru-serve`

#### Scenario: Everything is already cached
- **WHEN** every selected attachment has a valid cached result
- **THEN** no MinerU request is made and the server may be down

#### Scenario: A server that parses two documents at once
- **WHEN** a developer runs `just mineru-serve standard 2`
- **THEN** the server is started with `--tier standard --concurrency 2`

### Requirement: Extraction SHALL use the V1 tasks API
For one PDF attachment, the client SHALL create a task, upload the PDF, poll the task until the file reaches a final status, and download the result ZIP through the server's `/v1/tasks` API. Polls SHALL start at `[mineru].poll_interval_ms` and back off to at most 4 s while the status is unchanged. A per-file `error` or a non-`completed` final status SHALL fail the attachment with the server's `code` and `message`; so SHALL a parse running longer than `[mineru].parse_timeout` allows.

#### Scenario: Request sequence
- **WHEN** one PDF is extracted
- **THEN** the client sends `POST {url}/v1/tasks` with the file's name, size and SHA-256, `output_formats: ["default"]`, and the configured `tier` and `ocr_mode`
- **AND** it uploads the exact bytes with `PUT` to `files[0].upload.url`, sending every header listed in `files[0].upload.headers`
- **AND** it polls `GET {url}/v1/tasks/{task_id}` until the file status is `completed`, `failed` or `canceled`
- **AND** it downloads the ZIP from `files[0].result_url`, resolving a relative URL against `url`

#### Scenario: Successful parse
- **WHEN** the file reaches `completed`
- **THEN** the downloaded ZIP is validated and published to the cache

#### Scenario: Deadline exceeded
- **WHEN** with `parse_timeout = { per_page = 120, minimum = 600 }` a 22-page PDF is still `running` 2640 s after the first poll that found it `running`
- **THEN** the client sends `POST {url}/v1/tasks/{task_id}/cancel` (errors ignored) and fails that attachment with a timeout error, and other attachments continue

#### Scenario: Queueing does not count
- **WHEN** a 2-page PDF waits `pending` for 30 minutes behind other documents and then parses for 5 minutes
- **THEN** it does not time out: its deadline is the 600 s minimum, counted from when it started `running`

#### Scenario: Error envelope
- **WHEN** a request returns `{"error":{"code":"upload_expired","message":"…"}}`
- **THEN** the attachment fails with a message containing `upload_expired`

#### Scenario: A long parse
- **WHEN** a file stays `running` for ten minutes with a poll interval of one second
- **THEN** the polls space out to one every 4 s, and the first poll after it completes reports it

### Requirement: The API key SHALL stay on the configured origin
When `[mineru].api_key_env` is set, the client SHALL send `Authorization: Bearer <key>` only to URLs whose origin equals the configured `url` origin. It SHALL NOT forward the key to other origins or follow redirects with the key attached.

#### Scenario: Upload URL on object storage
- **WHEN** `upload.url` points to a different host
- **THEN** the PUT carries only the returned `upload.headers` and no bearer key

### Requirement: Result ZIPs SHALL be cached by content and request options
The cache key SHALL be SHA-256 over canonical JSON of the attachment key, the Zotero attachment `md5`, `tier`, and `ocr_mode`. The cache SHALL store the server's ZIP unchanged at `<cache_dir>/mineru/<key>.zip`, published through a temporary file in the same directory, fsync and rename. A cache hit SHALL require the ZIP to open and contain `structured_content.json`; an invalid entry SHALL be replaced by a fresh extraction.

#### Scenario: Zotero md5 changes
- **WHEN** a PDF is replaced in Zotero
- **THEN** its md5 changes, the key changes, and the next run re-extracts it

#### Scenario: Corrupt cache entry
- **WHEN** a cached ZIP cannot be opened
- **THEN** it is treated as a miss and overwritten

#### Scenario: Unsafe entry names
- **WHEN** a ZIP entry name is absolute or contains `..`
- **THEN** the ZIP is rejected as invalid and never extracted to disk

### Requirement: Documents SHALL be parsed from structured_content.json
The provider SHALL deserialize `structured_content.json` using hand-written serde types with unknown fields ignored. `metadata.producer.name` SHALL equal `mineru`. Every block type SHALL be kept, so that the chunking policy decides what to drop. Unknown types SHALL be passed through for the chunker to treat as text. There SHALL be no example-derived schema generation for MinerU output.

#### Scenario: Accepted shape
- **WHEN** a document is parsed
- **THEN** the top level has `pages[]`, each with a 0-based `page_idx` and `blocks[]`
- **AND** each block has `type` and string `content`, and optionally `level`, a four-number `bbox` in [0,1], `image_source`, `continues_prev` (default false), and `captions[]` and `footnotes[]` of `{content, bbox?}`
- **AND** `metadata.producer.{name,version}` is read

#### Scenario: A block lacks bbox
- **WHEN** a block has no `bbox`
- **THEN** its location is unavailable and parsing succeeds

#### Scenario: A malformed bbox
- **WHEN** a `bbox` has other than four numbers
- **THEN** parsing fails for that document with an error naming the page index

#### Scenario: New block type appears
- **WHEN** a block has a type the provider does not know, such as `formula_group`
- **THEN** it is kept with its type and content

### Requirement: The MinerU client SHALL be generated from the server's OpenAPI document
The client SHALL be generated at build time from `openapi/mineru-api.json`: the server's `/openapi.json` converted to OpenAPI 3.0 by a deterministic, reviewable script with a recipe (`just mineru-openapi`) to refresh it from a running server. Requests to the configured origin SHALL use the generated operations; upload or result URLs on another origin SHALL use a minimal hand-written request without the key.

#### Scenario: Refreshing for a new MinerU version
- **WHEN** a developer runs `just mineru-openapi` against a running server
- **THEN** `openapi/mineru-api.json` is rewritten from its `/openapi.json`, the same input always gives the same file, and the next build generates the client from it without network access

### Requirement: The client SHALL report each document's phase
The client SHALL report the upload (its bytes, when it starts and ends), MinerU queueing the file (`pending` or `waiting-file` after the upload), parsing (`running`), the parse's end with the server's timing (`parse.duration_ms`, else `finished_at − started_at`, and the task's `started_at`..`finished_at`), and the download (its size from `content-length` and the bytes received). Status changes SHALL be reported once each.

#### Scenario: A queued document
- **WHEN** the upload succeeds and the next poll finds the file `pending`, then `running`, then `completed` with `parse.duration_ms = 29819`
- **THEN** the client reports uploading, uploaded, queued, parsing, parsed with 29.819 s, downloading and downloaded, in that order

### Requirement: A MinerU server that stops answering SHALL end the run
A MinerU request that gets no answer or part of one (refused, dropped or timed-out connection, body cut off) SHALL be sent again after 4 s; a download starts over. 15 such failures in a row over the whole run, any answer resetting the count, SHALL end the extraction: documents in flight and not yet started fail with `MinerU at URL stopped answering after 15 attempts`, and `index extract`, `sync` and `rebuild` exit non-zero. Requests SHALL time out after 120 s.

#### Scenario: The server dies during a run
- **WHEN** the server is killed while two documents are parsing and five wait, and it refuses connections from then on
- **THEN** after about 30 s every one of the seven fails with `MinerU at http://127.0.0.1:8000/ stopped answering after 15 attempts`, documents extracted before stay, and the command exits non-zero

#### Scenario: A short outage
- **WHEN** 14 polls in a row get no answer and the next is answered
- **THEN** extraction continues, and a later outage counts from zero

#### Scenario: A download cut off
- **WHEN** the result ZIP's response ends before its `content-length`
- **THEN** the client downloads it again from the beginning and the attachment succeeds
