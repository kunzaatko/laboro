## Context

Zotero 10's local API (`chrome/content/zotero/xpcom/server/server_localAPI.js`) is "a reasonably complete local implementation of the Zotero API". Its rules, from the source and verified on 10.0.10:

- Reads need no authentication. Writes (POST, PUT, PATCH, DELETE) need a local API key (`Zotero-API-Key` header) and `Zotero-Server-ID` (sent back on every response; missing → 428, mismatch → 412).
- Keys come from `POST /api/local/authorize` `{"appName": …}`, which blocks on a Zotero dialog: Allow (single-use key), Always Allow (persistent), Deny. Response `{"key", "remember"}`; a 401 means re-authorise.
- Versions are local and unrelated to web versions; clients should partition cached versions by server ID.
- Batches of at most 50 objects, like the web API. File uploads use the same authorize → upload → register flow, with the upload URL on the local server; partial (binary diff) uploads are not implemented.
- No rate limits; JSON is not byte-identical to the web API; quick search and sort orders may differ; group metadata is minimal.

Verified 2026-12-17 on the test profile: create item, create attachment, upload a 2.2 MB PDF, read back, multi-delete. The same item read `version: 0` locally and `2166` on the web.

## Goals / Non-Goals

**Goals:** every write goes local when it can; reads and writes agree on versions; no rate limits in normal use or tests; the web API remains a working fallback.

**Non-Goals:** removing the web API; syncing or reconciling versions between the two APIs; group-library permission modelling beyond what the APIs enforce.

## Decisions

### D1. One backend preference for reads and writes

A request selects its backend once: local when the local API passes its health check (and, for writes, supports writes and has a key), otherwise web. Reads keep their current policy; writes adopt it. An operation (one tool call, one CLI command's write batch) never switches backend after its first request, and a failed write is never retried through the other backend. `context.source` names the backend in every result.

### D2. When the web API is used for writes

`write_backend = "auto"` (default) uses the web API only when, before any write: the local API is unreachable or disabled, or it does not support writes (no `/api/local/authorize`, or write methods answer 404/405/501), or Zotero's server ID changes between the read and the write. A denied or failed authorisation is an error, not a fallback, because the user said no to writes on this machine. `local` never uses the web API; `web` restores today's behaviour.

### D3. Versions are per backend

The expected versions a caller sends are meaningful only for the backend they came from. Write tools document this and report `context.source` with conflicts. A version from the other backend produces a 412 conflict, which is safe; the conflict result carries the current version from the backend that was written to, so the caller can retry. The selection being shared with reads (D1) makes the mixed case rare (Zotero quit between a read and a write).

### D4. Local key handling

Shared with `metadata-translation`: keys are requested on first need (the call waits for the dialog; tool descriptions say so), persistent keys are stored per server ID in `<cache_dir>/zotero-local-keys.json` (mode 0600), single-use keys are used once and not stored, keys are never logged, 401 triggers one re-authorisation. `laboro zotero authorize` requests and stores a key without writing anything; `laboro zotero authorize --forget` deletes the stored key.

### D5. One write client shape

The local write client speaks the same request shapes as the web client (items, collections, attachments, file upload). Where the generated SDK's operations match, the local client reuses them with the local base URL and the extra headers; differences (upload URL host, no partial uploads) are handled in the client, not in callers.

### D7. Command-line override, decided by the user only

The backend is the user's decision, never the model's. Every writing CLI command (`item add`, `item enrich`, and future ones) takes `--write-backend auto|local|web`, and `laboro mcp --write-backend …` sets it for the whole server session (the MCP client configuration holds the flag). MCP tools have no backend parameter. Precedence: the command-line flag, then `[zotero].write_backend`, then `auto`. `local` fails when the local API cannot write; `web` fails when no authenticated web client exists. The error for a denied local authorisation names `--write-backend web` (and, in MCP results, the server flag and the config key), so choosing the web API is always an explicit user action. Results report the backend used in `context.source`.

### D8. Web API backoff (fixes `ZoteroMCP-yxf`)

The transport already specifies server-directed pauses, but `Retry-After` and `Backoff` are read only from responses the OpenAPI document declares; most endpoints declare no `429`, so it arrives as an unexpected response and its headers are dropped, and retries fall back to the 2-second capped exponential delay, which keeps a rate-limited key blocked. The client reads both headers from every response, whatever its status or how the generated SDK classifies it. A `Retry-After` longer than a cap (10 minutes) is not slept through: the request fails with the time to wait. Creates (`POST`) carry a `Zotero-Write-Token` (both APIs support it; the client already sends one when no library version precondition is given) and are retried after `429` and `503` with `Retry-After`, the two statuses where Zotero has not processed the request; a repeat of a processed token answers `412`, reported as "already written, re-read before retrying". Transport errors on `POST` are still not retried.

### D6. Tests

Write integration tests target the local test profile in the `default` nextest profile when a local key for the test profile's server ID is stored; otherwise they are skipped with a message naming `laboro zotero authorize`. A web-API subset (create, patch, conflict, upload, trash) stays in `gate`. Unit tests cover the selection decision table (including each override), the key store, and header handling on undeclared statuses (httpmock `429` with `Retry-After`, `200` with `Backoff`, write-token retry) with httpmock.

## Implementation notes and deviations

Recorded while implementing tasks 2.1-5.1.

- **Write capability (D2).** A local API counts as write-capable when its responses carry `Zotero-Server-ID` (Zotero 10 sends it; older versions do not) and, when a key has to be requested, `/api/local/authorize` exists (404, 405 or 501 mean no write API, which falls back under `auto`). Write methods are not probed separately: probing would itself be a write. The server ID is captured at the driver's startup health check and compared when a write service is opened; a different ID (another Zotero installation or profile) falls back under `auto` and fails under `local`.
- **Key renewal (D4).** The one re-authorisation after a `401` happens per request in the service layer (`ZoteroService::raw_call` with the session's `LocalAuth`), not in a wrapper around a whole operation: the failed request is resent once with the new key, concurrent requests share one prompt, and a refusal is remembered for the rest of the operation (later requests fail without asking again). The refusal reaches callers as a `401` error whose message names `--write-backend web` and `[zotero].write_backend`.
- **No prompt where nothing is written.** Dry runs and previews select a keyless local service (`ZoteroDriver::dry_run_write_service`) and never show the dialog. `laboro zotero authorize` does not prompt when a key for the running Zotero is already stored (it says so), and `--forget` needs the running Zotero to know which server ID's key to delete. The integration tests never prompt either (`without_local_prompt`).
- **Attachment creates (D5).** Zotero applies a created item's JSON fields in order and refuses `filename` before `linkMode` ("Link mode must be set before setting attachment path", seen on the local API). Serialised bodies order fields alphabetically, so attachments are created without `filename`, which follows in a `PATCH` of the new attachment before the upload (`ZoteroService::create_attachment`, used by `attach_file` and the translation PDFs); a failed patch deletes the attachment again. This adds one request per attachment on both APIs. Attachment items that callers create directly through `zotero_write_items` are sent as given.
- **Cap on pauses (D8).** A pause longer than 10 minutes (from `Retry-After` or `Backoff`) fails the request at once with a `429` naming the time to wait, and so does every later request of the client while the pause lasts. Creates with a library-version precondition (no write token) are also resent after `429` or `503` with `Retry-After`: Zotero has not processed them, and the precondition makes a repeat safe. Error messages of status errors name the `Retry-After` wait.
- **Tests (D6).** Each test body is generated once per backend as `<test>::local_write_integration` (default profile) and, for the web subset, `<test>::web_write_integration` (gate only; the default profile filters `web_write_integration`). A test that creates and deletes an item deletes it permanently (`trash_item` is a `DELETE` on both APIs). The live local tests confirmed that local versions behave as the web's do: writes bump versions and stale versions answer `412`.

## Risks / Trade-offs

- **Zotero 10 only.** Older Zotero versions keep using the web API; the fallback must stay tested.
- **Dialog in the middle of a tool call.** The first local write blocks until the user answers; MCP clients with short tool timeouts may give up. `laboro zotero authorize` avoids this.
- **Behavioural differences.** Quick search and sort orders differ locally; results already name their source.
- **Sync.** Local writes reach zotero.org only through Zotero's own sync; users without sync keep the changes local, which is their choice.
