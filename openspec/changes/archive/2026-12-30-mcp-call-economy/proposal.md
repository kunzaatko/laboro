## Why

An analysis of 645 logged MCP calls (about 4.2 M response tokens) found that about a third was avoidable: agents re-read pages that a cut response had split, read 130 whole pages to collect figures, fetched items again for citation data a hit lacked, received the same item metadata with every hit, and every session paid about 26–35K tokens for a 105 KB tool list, mostly output schemas that expand Zotero's full item schema three times.

## What Changes

- **BREAKING** `zotero_semantic_search` returns item metadata once per response in a top-level `items` map by item key (title, creators, year, item type, DOI, citation key); hits keep only `item_key`. `index search --json` follows.
- Hits' items carry `DOI` and `citation_key`; the parent payload allowlist adds `citationKey` (a metadata refresh on the next sync, no embedding calls).
- **BREAKING** `zotero_read_document` puts only the text in `content`; `structuredContent` keeps the whole result.
- `pages` reads return whole pages that fit and name the next page; a page is cut by characters only when it alone exceeds the limit.
- New part `figures` and resource `laboro://attachments/{key}/figures`: every figure and table with its page, caption and image URI, no body text.
- The outline gives sizes in tokens only.
- **BREAKING** Output schemas describe `fields`, `notes`, `attachments` and `fulltext` as plain JSON objects; `zotero_search_items` gets its own item type without notes, attachments and full text.
- `include.fields` accepts a list of field names as well as `true`.
- Descriptions and instructions: a cost signal on `limit`, the configured response limit in the read tool's description, the write workflow and the filter field names in the instructions.
- `update_tags` rejects `set` combined with `add` or `remove`.
- A Qdrant that cannot be reached is reported as such, retryable, with what the user must start.
- The `zotero-write-tools` Purpose no longer says writes go through the web API only.

## Capabilities

### Modified Capabilities

- `zotero-read-tools`: item summaries, field selection, structured results, read parts.
- `semantic-search`: hits and the items map, unreachable Qdrant.
- `mcp-resources`: instructions, outline sizes, page reads, figures resource.
- `semantic-point-payload`: `citationKey` in the parent allowlist.
- `zotero-write-tools`: Purpose, tag-update exclusivity.

## Impact

`src/delivery/mcp/` (tools, models, summary, reading, resources), `src/semantic/search.rs`, `src/semantic/payload.rs`, `src/semantic/mineru/outline.rs`, `src/semantic/qdrant.rs`, `src/zotero/service.rs`, `src/delivery/cli.rs` (`index search --json`), tool surface snapshots, `docs/`. Existing indexes gain citation keys on the next sync through a payload update.
