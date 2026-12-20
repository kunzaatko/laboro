## Why

Tool results reach clients as JSON inside text blocks, with no `structuredContent` and no `outputSchema`. Clients must parse strings and cannot know a result's shape before calling.

## What Changes

- Every MCP tool declares an `outputSchema` derived from its result type and returns its result as `structuredContent`, with a JSON copy as the one text block for clients that read `content`.
- The separate summary text block is dropped; `summary` stays in the result.
- `zotero_read_document` carries the part's text as `document.text` in `structuredContent`; in `content`, the JSON copy (without the text) is followed by the text as Markdown.

## Impact

- `src/delivery/mcp/tools.rs`, `src/delivery/mcp/models.rs`; tool-surface snapshots gain `outputSchema`.
- `jsonschema` becomes a dev-dependency (already built for Progenitor) to check results against the schemas in tests.
- Clients that read the first text block as the summary now get JSON.
