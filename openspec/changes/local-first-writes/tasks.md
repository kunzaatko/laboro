## 1. Prerequisite

- [ ] 1.1 Archive `metadata-translation`; rebase this change's `zotero-library-driver` delta onto the requirement text it leaves behind; reuse its local write client and key store.

## 2. Driver and clients

- [ ] 2.1 `[zotero].write_backend` (`auto`, `local`, `web`) with tests; sample config.
- [ ] 2.2 Local write client for items, collections and attachments (including file upload) with `Zotero-API-Key` and `Zotero-Server-ID`; reuse generated SDK operations where shapes match.
- [ ] 2.3 Write-service selection (D1, D2): decision-table unit tests (unreachable, read-only Zotero, denied, server ID changed, each `write_backend`).
- [ ] 2.4 Backoff (D8, fixes `ZoteroMCP-yxf`): read `Backoff`/`Retry-After` from every response including undeclared statuses; 10-minute cap; write-token retries of creates after `429`/`503`; httpmock tests.
- [ ] 2.5 Conflicts and results carry the writing backend's version and `context.source` (D3).

## 3. Delivery

- [ ] 3.1 `laboro zotero authorize [--forget]`; `--write-backend` on writing CLI commands; `write_backend` on every MCP tool that can write (D7); denied-authorisation errors name the override.
- [ ] 3.2 Write tool descriptions: versions are per backend; the first local write may wait for Zotero's dialog. Tool-surface snapshot.

## 4. Tests

- [ ] 4.1 Write integration tests against the local test profile in `default` when a key is stored (skip with a hint otherwise); web subset stays in `gate`.

## 5. Documentation

- [ ] 5.1 `ARCHITECTURE.md` invariant 8 and the change guide; `AGENTS.md` test tiers; docs site (configuration, MCP clients, contributing/testing).
