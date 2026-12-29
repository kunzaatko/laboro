## Why

A review of the MCP surface against documented practice (Anthropic's guidance on tools for agents, the MCP specification 2026-07-28, GitHub's and Block's servers) found avoidable cost and friction: every response repeats empty fields and the library context, item summaries name collections only by key, search hits repeat derivable page URIs and long references, the instructions repeat the tool descriptions, some descriptions say too little, schemas carry developer comments and wrong bounds, `create_item` has no shape, and clients that cannot let the model read resources cannot reach the documentation, facets or images.

## What Changes

- **BREAKING** Read results drop `context`; every result omits `warnings` and `partial_failures` when empty. Write results keep `context`; lookup and enrichment carry it when they write.
- **BREAKING** Item summaries list collections as `{key, name}`.
- **BREAKING** `zotero_semantic_search` takes `detail` (`concise`, the default, or `full`): concise hits leave out `references` and the page URIs in `resources`.
- **BREAKING** `zotero_read_document` drops `part: metadata` (`zotero_get_items` with `include.attachments` returns the record) and takes a `uri` as an alternative to `attachment_key` and `part`: any `laboro://` URI, images returned as image content. `document` fields that only a part read has become optional.
- **BREAKING** A missing resource is an invalid-params error (-32602), as MCP 2026-07-28 specifies.
- Shorter server instructions (the reading flow, keys in filters, writes only when asked, the profiles); tool descriptions say when to use each tool; `create_item` gets an example; schema text loses developer comments; `limit` and `pages.start` get their real minimums.

## Capabilities

### Modified Capabilities

- `zotero-read-tools`: envelope, item summaries, `zotero_read_document` parts and `uri`, schema bounds.
- `zotero-write-tools`: write envelope omits empty arrays.
- `mcp-resources`: instructions content, not-found error code, hit resource links.
- `semantic-search`: hit detail.

## Impact

`src/delivery/mcp/{models,tools,resources,reading,summary,server}.rs`, `src/zotero/contracts.rs` (schema text), the tool surface snapshots, `docs/mcp-clients.md`, `docs/search.md`. MCP clients that read `context`, `metadata` or the old collection list must adapt.
