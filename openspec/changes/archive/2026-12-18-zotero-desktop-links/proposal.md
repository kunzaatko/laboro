## Why

A model that finds a passage through `zotero_semantic_search` can name the item key and page, but the user cannot click either. Zotero desktop handles `zotero://` links that select an item in the library or open a PDF at a page. Storing those links in each point lets the model cite a passage as a link that opens the right page, and lets anything reading the collection directly do the same.

Laboro's own MCP content resources also use the `zotero://` scheme (`zotero://attachments/…/pages/3`), but Zotero desktop does not handle them. A model given both kinds would hand the user links that do nothing.

## What Changes

- **Links in the payload.** Each point gets a `links` root:
  - `item`: `zotero://select/…/items/{parent}`, which selects the parent item;
  - `pdf`: `zotero://open-pdf/…/items/{attachment}`, which opens the PDF;
  - `pages`: one `zotero://open-pdf/…/items/{attachment}?page=N` per page of the chunk.
  
  The library part is `library` for a user library and `groups/{id}` for a group.
- **Hits carry the links.** `zotero_semantic_search` hits include `links`. The server instructions and the point-schema resource say that these open in Zotero and are the way to cite a passage to the user.
- **No re-embedding.** The links are covered by the metadata hash, so existing points get them through a payload-only update on the next sync.
- **BREAKING: MCP content resources move to `laboro://`.** `laboro://attachments/{key}/pages/{n}`, `laboro://items/{key}/abstract` and the docs resources follow, so every remaining `zotero://` URI the model sees opens in Zotero desktop.

## Capabilities

### Modified Capabilities
- `semantic-point-payload`: a fifth payload root `links`.
- `semantic-search`: hits carry `links`.
- `mcp-resources`: resource URIs use the `laboro://` scheme.

## Impact

- `src/semantic/payload.rs`, `src/semantic/index.rs` (links root, metadata hash), `src/semantic/search.rs` (hit links), `src/semantic/resource_uri.rs`, `src/delivery/mcp/resources.rs`, `src/semantic/docs.rs` (scheme, docs).
- MCP clients that stored `zotero://attachments/…` resource URIs must use the `laboro://` ones.
