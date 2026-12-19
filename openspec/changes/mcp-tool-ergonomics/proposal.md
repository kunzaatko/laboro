## Why

Models use the MCP surface in a few typical flows, and the current tools fit them badly:

- After `zotero_semantic_search` the model wants more context around a hit. It can read one page or the whole extracted document, but nothing in between, and it cannot see what a read will cost before making it. The document resource of a long book fills its context.
- `zotero_get_attachment_content` mixes metadata, Zotero full text and an unimplemented page mode behind two discriminators, and many clients do not let the model read resources at all.
- `zotero_list_collections` pages with an opaque cursor that advanced by the requested limit instead of the number of results requested from Zotero, so pages were skipped; it ignored `include_trashed` and `root_collection_key`, and returned flat Zotero records the model had to assemble into a tree.
- `zotero_search_items` and `zotero_get_items` return raw Zotero records: long, without PDF attachments or Zotero links, and models call `zotero_get_items` once per item.
- `ping` is noise in the tool list.

## What Changes

- **Layered document reading.** New resources `laboro://attachments/{key}/sections` (the outline: the heading tree with positions, printed headings, pages, sizes and the number of images, tables and equations, plus the sizes of the whole `document` and of Zotero's `fulltext`) and `…/sections/{section}` (one section's own text and a summary of its subsections). Section, page and document text is MinerU's own Markdown for that span. A new `…/fulltext` resource serves Zotero's full text. Sections are addressed by their position in the heading tree (`2.3`), with the text before the first heading as `0`.
- **Hits link their section.** Chunk hits gain `section`, the URI of the section that holds the chunk; document hits gain `attachments`, the item's PDF attachments with their outline URIs.
- **Images as links.** All Markdown the server returns (document, sections, pages) links images by their `laboro://` resource URIs instead of MinerU's relative paths.
- **Response limit.** Every content response (document, fulltext, outline, sections, pages) is capped by `[mcp].max_response_chars` (default 20000), cut at a block boundary, says so, and names its continuation: `offset` for the tool, `?offset=N` on the resource URI.
- **BREAKING:** `zotero_get_attachment_content` is replaced by `zotero_read_document(attachment_key, part, section?, pages?, offset?)` with `part` one of `outline`, `section`, `pages`, `document`, `fulltext`, `metadata`; it shares its implementation with the resources. A parent item key reads the item's first PDF.
- **BREAKING:** `zotero_list_collections` returns the whole collection tree (key, name, parent, item count, children) in one call, or the subtree of `parent`; no paging. `include_trashed` is sent to Zotero.
- **BREAKING:** `zotero_search_items` and `zotero_list_tags` page with plain `offset` and `limit` (capped at 100) and return `total` and `next_offset`; the cursor is gone.
- **BREAKING:** `zotero_search_items` and `zotero_get_items` return one item summary (key, citation key, title, creators, year, type, DOI, collections, tags, PDF attachments, Zotero link); `include` adds full fields, notes, attachments and full text.
- **BREAKING:** the `ping` tool is removed.
- Server instructions, the MCP docs page, the search page and ARCHITECTURE.md describe the layered flow.

## Capabilities

### Modified Capabilities

- `zotero-read-tools`: the tool set, item summaries, the collection tree, offset paging, `zotero_read_document`.
- `mcp-resources`: outline, section and fulltext resources, image links, the response limit and continuations, instructions.
- `semantic-search`: hits carry their section or their PDF attachments.
- `semantic-index-configuration`: `[mcp].max_response_chars`.

## Impact

- Code: `delivery::mcp::{tools,models,resources}`, a new `delivery::mcp::reading` shared by the tool and the resources, a new pure `semantic::mineru::outline` beside the chunker, `semantic::resource_uri`, `semantic::search` (hit fields), `zotero::service` and `driver` (offset paging, collection listing with `includeTrashed`), `config` (`[mcp].max_response_chars`), `openapi/zotero-web-api.json` (`includeTrashed` on `listCollections`).
- No index change: chunk payloads keep their layout; the section of a hit is resolved from the cached extraction at read time.
- Clients that called the removed or reshaped tools must adapt; the tool surface snapshots change.
- Docs: `docs/mcp-clients.md`, `docs/search.md`, `docs/configuration.md`, `src/config/sample.toml`, ARCHITECTURE.md.
