## MODIFIED Requirements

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
For one PDF attachment, the client SHALL create a task, upload the PDF, poll the task until the file reaches a final status, and download the result ZIP through the server's `/v1/tasks` API. Polls SHALL start at `[mineru].poll_interval_ms` and back off to at most 4 s while the file's status is unchanged. A per-file `error` or a non-`completed` final status SHALL fail the attachment with the server's `code` and `message`.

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
- **WHEN** `timeout_seconds` elapses before a final status
- **THEN** the client sends `POST {url}/v1/tasks/{task_id}/cancel` (errors ignored) and fails that attachment with a timeout error, and other attachments continue

#### Scenario: Error envelope
- **WHEN** a request returns `{"error":{"code":"upload_expired","message":"…"}}`
- **THEN** the attachment fails with a message containing `upload_expired`

#### Scenario: A long parse
- **WHEN** a file stays `running` for ten minutes with a poll interval of one second
- **THEN** the polls space out to one every 4 s, and the first poll after it completes reports it

## ADDED Requirements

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
