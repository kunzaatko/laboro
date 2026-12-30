## Context

The MCP call log showed where responses were spent; `docs/` and the tool surface snapshots describe today's shapes. Agents must not set response limits, so sizes are controlled by shape, not by a `max_chars` argument.

## Decisions

- **Items map, not grouping.** Hits stay in score order; their item fields move to `items` keyed by `item_key`. Grouping or reordering hits was removed before (`group_by_item`) and stays out.
- **Citation key through the parent hash.** Adding `citationKey` to `PARENT_FIELDS` changes each point's `index.parent_hash`, so the next sync rewrites the parent payload in place (`set_payload`); no fingerprint changes, no embedding calls. `PAYLOAD_VERSION` stays.
- **One text channel for reads.** `content` of `zotero_read_document` is the text (which already ends with how to read on); clients that need the metadata read `structuredContent`. The other tools keep their JSON text copy: they are small and the copy serves clients without structured content.
- **Page-aware pages.** Pages are added whole while they fit the response limit; the result names the next page to read. A first page larger than the limit falls back to the character cut with `offset`. A page is never split across two responses otherwise, so a cut cannot lose a page's tail.
- **Figures from the extraction.** The figures list comes from MinerU's blocks (`image`, `chart`, `table` with their captions and images), collected while the outline is built; it needs no Qdrant request. LLM descriptions live in the index, not the cache, and are left out.
- **Opaque nested records in schemas.** `fields`, `notes`, `attachments` and `fulltext` are Zotero's own records; their schema is a plain JSON object (`fields`, `fulltext`) or a list of objects. The data returned is unchanged.
- **Field lists.** `include.fields` is `true` or a list of Zotero field names; a list returns only those present fields.
- **Unreachable Qdrant.** A gRPC `Unavailable` status or a connection error marks the request error as unreachable; the tool error names the URL, says the user must start Qdrant and that a retry may succeed.

## Risks

- Clients reading `content` of `zotero_read_document` as JSON lose the metadata there; `structuredContent` has it.
- Clients that read hit titles from hits must read `items`.
