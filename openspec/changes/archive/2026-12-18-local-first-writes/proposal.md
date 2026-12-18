## Why

Laboro writes to Zotero only through the web API. That was the only option when the design was made: Zotero 7's local API was read-only. Zotero 10 (10.0.10 tested on 2026-12-17) ships a write-capable local API that mirrors the web API, including the three-step file upload, with no rate limits. Writing through the web API costs us three things:

- **Rate limits.** Batches and the write integration tests get 403/429, so `just test-gate` can run only rarely.
- **Version mismatch.** Reads are local-first, but local and web versions are unrelated (the same item is version `0` locally and `2166` on the web). A version the model reads locally is meaningless as `If-Unmodified-Since-Version` for a web write, so updates after local reads are expected to fail with 412.
- **Latency and visibility.** A web write appears in local reads only after Zotero desktop syncs, so a read right after a write can miss it.

## What Changes

- **Local-first writes.** All Zotero writes (`zotero_write_items`, `zotero_write_collections`, `zotero_write_attachments`, and the metadata-translation operations) go to the local API when Zotero is running with a write-capable local API, and to the web API otherwise. The choice is made once per operation, before anything is written; an operation never switches API halfway or retries a failed write through the other API.
- **One backend per request for reads and writes.** Reads and writes follow the same preference, so the versions a caller reads come from the API it writes to; results keep naming the backend in `context.source`.
- **Local write authorisation.** The local API needs an app key approved in Zotero's dialog. Laboro requests it when a write first needs it, stores keys you "Always Allow" per Zotero instance (`Zotero-Server-ID`) in a private file, and re-authorises on 401. A new `laboro zotero authorize` command does this ahead of time. A denied authorisation fails the write; it does not silently fall back to the web API.
- **Configuration and command-line override.** `[zotero].write_backend = "auto" | "local" | "web"` (default `auto`). The user can override it on the command line with `--write-backend`: on each writing CLI command, and on `laboro mcp` for the whole server session. MCP tools take no backend parameter, so the model never chooses the backend. A denied-authorisation error names the override.
- **Web API backoff.** `Backoff` and `Retry-After` are honoured on every web response, including statuses the OpenAPI document does not declare (today a `429` arrives as an unexpected response and its headers are ignored, bead `ZoteroMCP-yxf`). Creates that carry a `Zotero-Write-Token` are retried after `429`, because Zotero rejects rate-limited requests before processing them and the token makes a repeat harmless.
- **Tests.** The write integration tests run against the local test profile (no rate limits) in the `default` profile when a local key is approved; a small web-API subset stays in `gate`.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `zotero-library-driver`: write service selection becomes local-first with web fallback; one selection policy for reads and writes.
- `zotero-write-tools`: writes are no longer web-only; conflict results name the backend.
- `zotero-module-boundary`: the typed routing facade preserves local-first writes.
- `semantic-index-configuration`: `[zotero].write_backend`.

## Impact

- `src/zotero/` driver and write service: a local write client (`Zotero-API-Key` local key, `Zotero-Server-ID`), the key store, the routing decision; generated SDK reuse for the local base URL where the request shapes match.
- `src/zotero/client.rs`: header parsing for every response status; write-token retries.
- `src/delivery/cli.rs`: `laboro zotero authorize`; `--write-backend` on writing commands and on `laboro mcp`.
- Specs, `ARCHITECTURE.md` (invariant 8 and the change guide), `AGENTS.md`, docs site (MCP clients, configuration, testing).
- Depends on `metadata-translation`, which introduces the local write client and key store for its own writes; this change generalises them. Archive `metadata-translation` first and rebase these deltas onto its `zotero-library-driver` change.
