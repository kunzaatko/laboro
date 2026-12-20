## 1. Filters

- [x] 1.1 Field table (D2); payload indexes for every path; test that the table and `PAYLOAD_INDEXES` agree.
- [x] 1.2 Filter types, validation with paths in errors, conversion to Qdrant conditions (D1, D3).
- [x] 1.3 `zotero_semantic_search`: `filter` replaces the fixed inputs; precise recursive schema; surface snapshot (D4).
- [x] 1.4 `index search --filter` (D6).

## 2. Resources

- [x] 2.1 `laboro://docs/semantic/filtering` generated from the table (D5).
- [x] 2.2 `laboro://search/facets/{field}{?profile}` (D5).

## 3. Finish

- [x] 3.1 Live check on an `eval_*` collection: a collection, year, tag exclusion, date and section filter each return what they should.
- [x] 3.2 Docs (`docs/search.md`, `docs/mcp-clients.md`); `just format`, clippy, `just test`, `just docs-build`, `openspec validate search-filters --strict`.
