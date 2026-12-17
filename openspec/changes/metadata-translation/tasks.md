## 1. Service and configuration

- [ ] 1.1 `[translator]` namespace (`base_url`, `timeout_secs`, `concurrency`) with defaults, ranges and tests; `src/config/sample.toml`; `index status`/`config path` unaffected.
- [ ] 1.2 `justfile`: translation server (`docker.io/zotero/translation-server`, version and digest pinned) in the `laboro` pod for every tier, readiness in `services-ready`, listed by `services-down`.

## 2. Domain (synchronous)

- [ ] 2.1 Identifier recognition and normalisation (DOI, ISBN-10/13 with checksum, PMID, arXiv old/new, URLs and prefixes), with tests.
- [ ] 2.2 Conversion of translated items to library item data: drop `key`/`version`, keep schema-valid fields per item type, warnings for dropped fields, child notes separated.
- [ ] 2.3 Identifier extraction from library items (D5 order) and duplicate matching (D4).
- [ ] 2.4 The merge (D6): fills, conflicts with normalised comparison, creators rule, excluded fields, type mismatch warning; snapshot tests of plans.

## 3. Translator client and operations

- [ ] 3.1 Translator HTTP client (`/search`, text/plain, one identifier per request, 501 → not found, timeout, bounded concurrency), httpmock tests with recorded public responses; live test behind `TRANSLATOR_URL`.
- [ ] 3.2 Lookup/add operation: dedupe within the request, duplicate search, create through the web API in batches of ≤ 50 with collections and tags.
- [ ] 3.3 Enrich operation: selection (keys, identifiers, collections, all regular top-level items), plan, apply with `If-Unmodified-Since-Version`, per-item results.

## 4. Delivery

- [ ] 4.1 MCP tools `zotero_lookup_identifier` (`identifiers`, `add`, `allow_duplicate`, `collections`, `tags`) and `zotero_enrich_items` (`items: [{key?, identifier?}]`, `apply`), write envelope; tool-surface snapshot updated.
- [ ] 4.2 CLI `laboro item add IDENTIFIER... [--apply] [--allow-duplicate] [--collection KEY] [--tag TAG] [--json]` and `laboro item enrich [IDENTIFIER...] [--item] [--collection] [--all] [--apply] [--json]`, line output and summary, planning spinner on a terminal.
- [ ] 4.3 Write-integration test (gate profile only): add by identifier into the test library, enrich a thinned copy, trash both.

## 5. Documentation

- [ ] 5.1 Docs page "Adding and enriching items"; services and configuration pages; README feature list; MCP clients page lists the tools.
