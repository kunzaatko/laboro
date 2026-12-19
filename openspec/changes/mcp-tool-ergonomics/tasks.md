## 1. Paging, collections and items

- [x] 1.1 Offset paging for `zotero_search_items` and `zotero_list_tags` (`offset`, `limit` capped at 100, `page.total`, `page.next_offset` advanced by the returned count); remove the hex cursor.
- [x] 1.2 `zotero_list_collections` as one tree with `parent` and `include_trashed` (`includeTrashed` on `listCollections` in the OpenAPI document).
- [x] 1.3 Item summaries for `zotero_search_items` and `zotero_get_items` with PDF attachments and the `zotero://select` link; `include` for full fields, notes, attachments and full text.
- [x] 1.4 Remove `ping`.

## 2. Document reading

- [x] 2.1 `semantic::mineru::outline`: the section tree from the chunker's headings, sizes and counts, outline and section Markdown, slices of MinerU's Markdown; tests on a standard-tier fixture.
- [x] 2.2 Image link rewriting and the `laboro://` URIs of outline, sections, fulltext and continuations (`?offset=N`).
- [x] 2.3 `[mcp].max_response_chars` (default 20000, at least 1000), sample configuration and docs; cutting at block boundaries with a notice and continuation.
- [x] 2.4 `delivery::mcp::reading` shared by the resources and `zotero_read_document`, which replaces `zotero_get_attachment_content`.
- [x] 2.5 Hits: `section` for chunk hits, `attachments` for document hits.

## 3. Documentation and verification

- [x] 3.1 Server instructions, `docs/mcp-clients.md`, `docs/search.md`, `docs/configuration.md`, ARCHITECTURE.md.
- [x] 3.2 Tool surface snapshots; gates: `cargo fmt`, clippy, nextest `ci`, `just docs-build`, `openspec validate mcp-tool-ergonomics --strict`, `just test`; a live stdio session against the test library.
