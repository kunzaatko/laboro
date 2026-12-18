## Context

Zotero's protocol handler (`chrome/content/zotero/ZoteroProtocolHandler.mjs`) serves:

- `zotero://select/library/items/{key}` and `zotero://select/groups/{id}/items/{key}`: select an item or attachment in the library.
- `zotero://open-pdf/library/items/{key}?page=N` and the `groups/{id}` form: open a file attachment. `?page=N` sets `pageIndex = N - 1`, so it is the physical page, not the printed label. It matches MinerU's 1-based page numbers. `zotero://open/…` is an alias.
- `?annotation={key}` opens at an annotation; Laboro does not index annotations.

## Decisions

### D1. A `links` root, not fields inside `zotero.*`

`zotero.parent_item` holds allowlisted Zotero fields verbatim; links are derived values. A separate root keeps the allowlist honest and gives later point levels (documents, equations, figures) one place for their links.

### D2. Library part from the configured library

`[zotero].library_type = "users"` gives `library`, which is how Zotero desktop names the signed-in user's library regardless of the user ID. `groups` gives `groups/{library_id}`. The links are built at index time from the configured identity, so a group library indexed with the wrong ID gets wrong links; status already reports the library.

### D3. Covered by the metadata hash, so no re-embedding

`index.parent_hash` currently hashes the projected `zotero.parent_item`. It becomes the hash over `zotero.parent_item` and the attachment's shared links (`links.item`, `links.pdf`), so on the first sync after the upgrade every point's hash differs and sync takes its existing payload-only update path. Nothing is re-embedded, and `PAYLOAD_VERSION` stays unchanged. Page links differ per point, so they are not hashed: the update reads each point's `chunk.pages` and writes `zotero.parent_item`, `links` and the hash in one ordered Qdrant batch per attachment (points grouped by identical pages), the hash last.

### D4. `laboro://` for MCP resources

Resource URIs are opaque to MCP, so the scheme is free to choose. `laboro://` makes the difference visible: `zotero://` opens Zotero desktop, `laboro://` is read through `resources/read`. The docs resources move too (`laboro://docs/semantic/point-schema`) for consistency.

## Risks

- Links need Zotero desktop on the reader's machine and, for groups, membership; elsewhere they do nothing. Hits keep `item_key` and `pages` for that case.
- A PDF whose physical page differs from MinerU's page count (rare: damaged files) opens at the wrong page.
