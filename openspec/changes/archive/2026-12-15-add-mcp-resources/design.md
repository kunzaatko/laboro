## Context

The server already holds a verified Zotero driver, the semantic search backend, and (through configuration) the MinerU result cache. Extraction is a separate, explicit step (`zotero-mcp index extract|sync`); the MCP server never extracts.

## Decisions

### D1. Resources never trigger work

Content resources read the cache only. Resolution is attachment key, then Zotero attachment `md5`, then the cache key derived with the configured MinerU `tier` and `ocr_mode` (the same derivation as extraction), then the ZIP entry. A missing entry is a resource error that names `zotero-mcp index sync --item <key>`.

*Why:* an MCP read must be cheap and predictable; minutes-long OCR on `resources/read` would time out clients.

### D2. A page is its Markdown text

`pages/{page}` returns the page's blocks from `structured_content.json` as Markdown in reading order, skipping header, footer, page number and aside text exactly like the chunker (the parser already drops them). Headings become Markdown headings by level. Page bitmaps would need a PDF renderer and are an open question.

### D3. Documentation is generated from code constants

The point-schema and filtering documents are built from `PAYLOAD_INDEXES`, the parent field allowlist, the attachment field mapping and the filter-to-path constants of the search module, so adding an index or field changes the document. Both are insta-snapshotted.

### D4. Item-type documentation reads the live Zotero schema

The schema JSON (`GET {local_base_url}schema`, fallback `GET {web_base_url}schema`) is fetched through the driver's gateway on first use and cached for the process. Only `itemTypes[].itemType`, `fields[].field/baseField`, `creatorTypes[].creatorType/primary` and the `en-US` labels are parsed; unknown fields are ignored. No schema snapshot is checked in.

### D5. Image names are validated

An image name must be a single path segment: it is rejected when empty or when it contains `/`, `\` or `..`. The cache already rejects unsafe ZIP entry names on publication. Blob mime types come from the extension (png, jpg, jpeg, gif, webp); other extensions are rejected.

## Risks / Trade-offs

- Resource reads resolve the attachment through Zotero (one request); if Zotero is unreachable the read fails with that error.
- A changed MinerU `tier` or `ocr_mode` in configuration changes the cache key, so resources for already-indexed attachments report a cache miss until re-extracted. This matches indexing behaviour.
- Open question: rendered page bitmaps.
