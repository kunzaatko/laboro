## Context

Measured on the test library (19 parents, 27 items) through a counting proxy in front of the local API:

| Command | Requests | Of which |
|---|---|---|
| `index status --all` / `sync --all --dry-run` | 22 | 19 `/items/{key}/children` |
| `index status --collection IC2PGST4` (15 members) | 51 | 31 `/items/{key}`, 15 `/items/{key}/children` |
| `item list --item A B C` | 4 | 3 `/items/{key}` |

Locally a children listing takes about 44 ms and an item read about 19 ms; listing the whole test library takes 129 ms. Both the local and the web API return child attachments in `/items` and in `/collections/{key}/items` (checked on the test collection against both).

After the change, through the same proxy (outputs identical to `trunk`; the collection listing returns the same items, ordered as the listing's top-level items):

| Command | Before | After |
|---|---|---|
| `index status --all` / `sync --all --dry-run` | 22 | 3 (library listing, availability check, one `/file` lookup for the uncached attachment) |
| `index status --collection IC2PGST4` | 51 | 4 |
| `item list --collection IC2PGST4` | 35 | 3 |
| `item list --item A B C` | 4 | 2 |
| `item list --all` | 2 | 2 |

Through the web API (local API unreachable), `index status --all` takes one listing request after key validation.

While checking the web path: indexing reads never sent the API key (only key validation did), so the web fallback failed with 403 on private libraries. The web client now sends `Zotero-API-Key` on every request as a sensitive default header.

## Decisions

### D1. Listings carry the attachments they returned

`ResolvedParentItem` gains the child attachments the listing that produced it returned, tagged with the observation source (local or web) and each item's server identity. `resolve_attachment_metadata` uses them when they come from the same source as the service asked; otherwise (a parent from the web fallback curated by the local service, title selectors, item keys) it lists the children as today. Curation, envelope checks, the parent check and pinned-attachment handling are the same code for both paths.

Alternatives: a per-service cache keyed by parent (stateful and stale in the long-running MCP server); a combined "parents with attachments" facade method (moves the planning progress steps into the Zotero layer).

### D2. `--all`: one walk of `/items`

Top-level items become parents as today; child attachments are grouped by `parentItem`; a standalone PDF attachment carries itself. Notes and other children are dropped.

### D3. Collections: one collection listing, one item listing per reached collection

The tree is built from `parentCollection` of the full collection listing (cycles and repeated roots handled by the visited set as today). Each reached collection's `/collections/{key}/items` gives the members (top-level items) and their child attachments. A member that is itself a child attachment (not produced by Zotero, kept for safety) resolves its parent through the batched key read.

### D4. Item keys: `itemKey` batches of 50

`resolve_parent_keys` reads keys in batches of 50 (the web API's maximum, used locally too), then the parents of attachment keys in a second batched round. A key absent from the response yields the same 404 read error a single read does, so classification (`item_not_found`) and the driver's local-to-web fallback behave as before: the driver re-reads only the keys whose local result may fall back. The local API also returns children of the requested keys; results are filtered to the requested keys.

### D5. Local listings are unpaged

Local requests omit `limit`. The page walk stops when the response holds all `Total-Results` objects, or on a short or empty page when no total is reported. An old local API that applies a default limit is still read completely through `start`. Web requests keep `limit=100`.

## Risks

- A local API that ignores `Total-Results` and applies a default limit would truncate listings. Zotero documents no default limit locally; the header is set by every Zotero version with the local API.
- Larger single responses: a 10,000-item library listing is a few megabytes of JSON, read once.
