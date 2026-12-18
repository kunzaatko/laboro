## 1. Prerequisite

- [x] 1.1 Archive `metadata-translation`; rebase this change's `zotero-library-driver` delta onto the requirement text it leaves behind; reuse its local write client and key store.

## 2. Driver and clients

- [x] 2.1 `[zotero].write_backend` (`auto`, `local`, `web`) with tests; sample config.
- [x] 2.2 Local write client for items, collections and attachments (including file upload) with `Zotero-API-Key` and `Zotero-Server-ID`; reuse generated SDK operations where shapes match.
- [x] 2.3 Write-service selection (D1, D2): decision-table unit tests (unreachable, read-only Zotero, denied, server ID changed, each `write_backend`).
- [x] 2.4 Backoff (D8, fixes `ZoteroMCP-yxf`): read `Backoff`/`Retry-After` from every response including undeclared statuses; 10-minute cap; write-token retries of creates after `429`/`503`; httpmock tests.
- [x] 2.5 Conflicts and results carry the writing backend's version and `context.source` (D3).

## 3. Delivery

- [x] 3.1 `laboro zotero authorize [--forget]`; `--write-backend` on writing CLI commands and on `laboro mcp` (D7; no MCP tool parameter); denied-authorisation errors name the override.
- [x] 3.2 Write tool descriptions: versions are per backend; the first local write may wait for Zotero's dialog. Tool-surface snapshot.

## 4. Tests

- [x] 4.1 Write integration tests against the local test profile in `default` when a key is stored (skip with a hint otherwise); web subset stays in `gate`.

## 5. Documentation

- [x] 5.1 `ARCHITECTURE.md` invariant 8 and the change guide; `AGENTS.md` test tiers; docs site (configuration, MCP clients, contributing/testing).
