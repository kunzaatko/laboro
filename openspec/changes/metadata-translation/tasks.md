## 1. Service and configuration

- [x] 1.1 `[translator]` namespace (`base_url`, `timeout_seconds`, `concurrency`) with defaults, ranges and tests; `src/config/sample.toml`; `index status`/`config path` unaffected.
- [x] 1.2 `justfile`: translation server (`docker.io/zotero/translation-server`, version and digest pinned) in the `laboro` pod for every tier, readiness in `services-ready`, listed by `services-down`.
- [x] 1.3 Source build: `deploy/translator/Containerfile`, `just translator-image [translators]`, `TRANSLATOR_FROM=source` in `services-up`.

## 2. Domain (synchronous)

- [x] 2.1 Identifier recognition and normalisation (DOI, ISBN-10/13 with checksum, PMID, arXiv old/new, URLs and prefixes), with tests.
- [x] 2.2 Conversion of translated items to library item data: drop `key`/`version`, keep schema-valid fields per item type, warnings for dropped fields, child notes separated.
- [x] 2.3 Identifier extraction from library items (D5 order) and duplicate matching (D4).
- [x] 2.4 The merge (D6): fills, conflicts with normalised comparison, creators rule, excluded fields, type mismatch warning; snapshot tests of plans.

## 3. Translator client and operations

- [x] 3.1 Translator HTTP client (`/search`, text/plain, one identifier per request, 501 → not found, timeout, bounded concurrency), httpmock tests with recorded public responses; live test behind `TRANSLATOR_URL`.
- [x] 3.2 Lookup/add operation: dedupe within the request, duplicate search, create in batches of ≤ 50 with collections and tags (through the backend of D12).
- [x] 3.3 Enrich operation: selection (keys, identifiers, collections, all regular top-level items), plan, apply with `If-Unmodified-Since-Version`, per-item results.

## 4. Delivery

- [x] 4.1 MCP tools `zotero_lookup_identifier` (`identifiers`, `add`, `allow_duplicate`, `collections`, `tags`) and `zotero_enrich_items` (`items: [{key?, identifier?}]`, `apply`), write envelope; tool-surface snapshot updated.
- [x] 4.2 CLI `laboro item add IDENTIFIER... [--apply] [--allow-duplicate] [--collection KEY] [--tag TAG] [--json]` and `laboro item enrich [IDENTIFIER...] [--item] [--collection] [--all] [--apply] [--json]`, line output and summary, planning spinner on a terminal.
- [x] 4.3 Write-integration test (gate profile only): add by identifier into the test library, enrich a thinned copy, trash both. Written; not run here (the gate profile runs before merging).

## 5. Documentation

- [x] 5.1 Docs page "Adding and enriching items"; services and configuration pages; README feature list; MCP clients page lists the tools.

## 6. Translator cache (D10)

- [x] 6.1 Cache of translator and open-access resolver answers under `<cache_dir>/translator/` (atomic writes through the helper shared with the MinerU and enrichment caches, 7-day TTL, removal after a successful write, `refresh`), a "Translator cache" section in `index status`, unit and MCP tests.

## 7. Open-access PDFs (D11)

- [x] 7.1 Resolver client (`services.zotero.org/oa/search`) with cached answers, arXiv candidates, ordering, `%PDF-` sniffing, size cap and timeouts, file names; recorded resolver fixtures.
- [x] 7.2 Attach on `add`/`apply` (`imported_url` child, upload through the chosen backend, cleanup of a fileless attachment), `pdf` in results and CLI lines, PDF presence check for enrichment.

## 8. Local-API writes (D12)

- [x] 8.1 OpenAPI: local-only `POST /local/authorize` with its request and answer schemas; the local write transport (`Zotero-Server-ID` on every request, local key) through the generated SDK and the gateway.
- [x] 8.2 Key store (`<cache_dir>/zotero-local-keys.json`, mode 0600, per server ID), authorisation on first need, 401 re-authorisation, denial as an error, web fallback only without a writable local API; backend chosen once per operation; re-planning when the read and write backends differ.
- [x] 8.3 Tests (D13): key store, authorisation outcomes, MCP-level local writes, denial, fallback warning, PDF attach.

## 9. Fixes found on the way

- [x] 9.1 `fix(zotero): keep type-specific item fields` — item data schemas keep undeclared fields; regression tests on `zotero_write_items` create/patch and typed reads.
- [x] 9.2 `fix(zotero): accept the 204 that registers an upload` — attachment uploads no longer fail at registration.
