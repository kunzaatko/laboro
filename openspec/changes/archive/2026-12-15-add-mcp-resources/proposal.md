## Why

`zotero_semantic_search` returns chunk text only. An agent that wants the surrounding page, a figure, or the abstract of a hit has no way to fetch it, and nothing tells an agent how the Qdrant payload is shaped, how filters map to it, or which fields each Zotero item type has. MCP resources and server instructions fit exactly this: read-only, addressable content and documentation.

## What Changes

- Send server `instructions` in the MCP `initialize` result and enable the `resources` capability.
- Add static documentation resources generated from the code's own constants: `zotero://docs/semantic/point-schema` and `zotero://docs/semantic/filtering`.
- Add Zotero item-type documentation: `zotero://docs/zotero/item-types` and the template `zotero://docs/zotero/item-types/{item_type}/fields`, sourced from the live Zotero schema (local API first, web API fallback), fetched once per process.
- Add document-content resources served only from the MinerU result cache: `zotero://items/{item_key}/abstract`, `zotero://attachments/{attachment_key}/document`, `.../pages/{page}`, `.../images/{image_name}`.
- Add a `resources` list (page and image URIs) to every `zotero_semantic_search` hit.

## Capabilities

### New Capabilities
- `mcp-resources`: server instructions, documentation resources and document-content resources.

### Modified Capabilities
- None. The `resources` hit field is specified in `mcp-resources`; the existing `semantic-search` requirements stay valid.

## Impact

- New `src/delivery/mcp/resources.rs` and `src/semantic/docs.rs`; `ServerHandler` is implemented explicitly in `src/delivery/mcp/tools.rs`.
- `SearchHit` gains `resources`; the `zotero_semantic_search` output schema snapshot changes accordingly.
- One direct dependency, `base64`, already present transitively through `rmcp`, for blob contents.
