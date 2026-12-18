# mineru-service-provider Specification

## Purpose

Define how Laboro uses MinerU to parse PDFs: as an HTTP client of a separately operated MinerU 4.x API server, with result ZIPs cached unchanged and documents read from their structured content.

## Requirements

### Requirement: MinerU SHALL be a separately operated API server
Laboro SHALL NOT start, supervise or install MinerU. It SHALL act as an HTTP client of a MinerU 4.x API server (`mineru-api` / `mineru-kit api-server`) at the configured `[mineru].url`. The repository SHALL provide a developer recipe (`just mineru-serve`) that runs a pinned server locally in the foreground, using a pinned `mineru` version through `uvx`.

#### Scenario: Server is not running
- **WHEN** a writing index command needs extraction and `GET {url}/v1/health` fails or does not report status `ok`
- **THEN** the command fails before processing any attachment, with an error naming the URL and pointing at `just mineru-serve`

#### Scenario: Everything is already cached
- **WHEN** every selected attachment has a valid cached result
- **THEN** no MinerU request is made and the server may be down

### Requirement: Extraction SHALL use the V1 tasks API
For one PDF attachment, the client SHALL create a task, upload the PDF, poll the task until the file reaches a final status, and download the result ZIP, all through the server's `/v1/tasks` API. A per-file `error` object or a non-`completed` final status SHALL fail that attachment with the server's error `code` and `message`.

#### Scenario: Request sequence
- **WHEN** one PDF is extracted
- **THEN** the client sends `POST {url}/v1/tasks` with JSON `{"files":[{"file_name":<basename>,"bytes":<size>,"sha256sum":<hex>}],"output_formats":["default"]}`, adding `tier` and `ocr_mode` when configured
- **AND** it uploads the exact bytes with `PUT` to `files[0].upload.url`, sending every header listed in `files[0].upload.headers`
- **AND** it polls `GET {url}/v1/tasks/{task_id}` at the configured interval until the file status is `completed`, `failed` or `canceled`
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
