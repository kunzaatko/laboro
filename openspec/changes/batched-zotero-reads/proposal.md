## Why

Selecting indexing targets reads Zotero one item at a time. `index status --all` lists the whole library, throws away the child attachments that listing already returned, and then lists the attachments of every parent separately: one request per item. A collection selection additionally reads every member (and every child attachment's parent) by key. On a large library this dominates `index status`, `index sync` and `item list`: a children listing costs about 44 ms locally, so 2,000 items spend about 1.5 minutes on them, and on the web API every one of those requests counts against the rate limit.

The Zotero API already offers what is needed: listings include child items with their `parentItem`, `itemKey` reads up to 50 items in one request, and the local API returns a whole listing in one response when no `limit` is given.

## What Changes

- **Whole library.** `--all` takes every parent and its child attachments from one walk of the item listing; no per-parent children listing.
- **Collections.** The subcollection tree comes from the one collection listing already read for name lookup; members and their child attachments come from each reached collection's item listing. No per-collection subcollection reads and no per-member item reads.
- **Item keys.** `--item KEY…` (and the parents of attachment keys) are read with `itemKey` in batches of 50. Keys missing from the local library are still read from the web API when it is configured.
- **Local paging.** The local API is read without a page limit, so a listing is one request; `Total-Results` is followed if a response holds fewer objects than it reports. The web API keeps pages of 100.
- Which targets are selected, how they are validated (server identity, envelope and parent checks) and how errors classify do not change.

## Capabilities

### Modified Capabilities
- `zotero-library-driver`: indexing reads are batched.

## Impact

- `src/zotero/indexing_service.rs` (listings, batching, prefetched attachments), `src/zotero/indexing_source.rs` (`ResolvedParentItem` carries the attachments its listing returned), `src/zotero/driver.rs` and `src/zotero/indexing.rs` (batched key resolution with web fallback), `src/semantic/extract.rs` and `src/zotero/listing.rs` (use batched key resolution).
- No configuration, CLI or MCP surface changes. Per-attachment file lookups for uncached attachments and title selectors are unchanged.
