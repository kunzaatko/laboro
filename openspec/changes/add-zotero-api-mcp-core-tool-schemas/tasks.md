## 1. Align configuration and public MCP contracts

- [x] 1.1 Update the MCP-facing request/response structs to remove per-call `library_id` and `library_type` from core tool inputs and add the common structured result context (`library`, `source`, version context, warnings, partial failures).
- [x] 1.2 Update MCP server configuration and service adapters so the active Zotero library context is sourced from configuration while remaining visible in every tool result.
- [x] 1.3 Replace the current tool registration metadata with the v1 core catalog of eight exact tool names and descriptions.

## 2. Implement the read-side v1 tool surface

- [ ] 2.1 Implement `zotero_search_items` with the required `query`, `filters`, `sort`, `page`, and `include` request sections and cursor-based pagination metadata in its result.
- [ ] 2.2 Implement `zotero_get_items` so one request can return normalized item bundles with optional expansions for notes, attachments, collections, tags, relations, and full-text views.
- [ ] 2.3 Implement `zotero_list_collections` and `zotero_list_tags` with explicit scope/filter inputs and cursor-aware structured outputs.
- [ ] 2.4 Implement `zotero_get_attachment_content` with explicit target discrimination and content-mode handling for metadata, full-text, file-reference, and page-scoped attachment reads.

## 3. Implement the write-side v1 tool surface

- [ ] 3.1 Implement `zotero_write_items` as a discriminated batch-operation tool covering create, patch, trash, note, tag, relation, and collection-membership mutations.
- [ ] 3.2 Implement `zotero_write_collections` as a discriminated batch-operation tool covering create, rename, reparent, and trash workflows.
- [ ] 3.3 Implement `zotero_write_attachments` as a discriminated batch-operation tool covering file-backed attachment creation, replacement, and trash workflows.
- [ ] 3.4 Ensure all write tools enforce expected-version preconditions for existing objects, support optional create-time library preconditions where applicable, and return structured per-operation conflict outcomes.

## 4. Preserve routing, output, and non-semantic invariants

- [ ] 4.1 Ensure read tools continue to route only through the local API and write tools continue to route only through the web API.
- [ ] 4.2 Ensure every core tool returns structured normalized results plus a short text mirror and does not regress to markdown-only primary outputs.
- [ ] 4.3 Ensure the native Zotero search tool remains separate from the semantic-search capability and does not delegate to Qdrant-backed retrieval.

## 5. Verify and document the new tool contracts

- [ ] 5.1 Add or update unit tests for tool-schema validation, discriminated operation handling, response-envelope structure, and conflict mapping.
- [ ] 5.2 Add or update integration tests for read-side tool behavior, including pagination/context preservation and attachment-content retrieval.
- [ ] 5.3 Add or update integration tests for write-side behavior, including optimistic concurrency, partial success reporting, and attachment-write workflows.
- [ ] 5.4 Update `ARCHITECTURE.md`, contributor-facing docs, and any MCP tool documentation so the v1 tool catalog, configuration-scoped library selection, and structured output contract are explicit.
