## Context

The MCP tools read through the Zotero driver (local API first, web fallback) and search Qdrant points whose payload carries `zotero.parent_item.collections` as of the last sync. Zotero's API has no multi-collection or recursive query: `/collections/{key}/items` covers one collection without its subcollections.

## Decisions

### D1 The scope is a set of collection keys, resolved per call
`--scope` / `LABORO_MCP_SCOPE` name collections by key or unique name; an unknown or ambiguous name fails the server start. The flag wins over the variable. The expanded set (the named collections and all their descendants) is resolved from the collection listing and cached for a short time (30 s) so a subcollection added later joins the scope without a restart. A trashed collection is not in scope.

### D2 Membership
An item is in scope when one of its `collections` is in the expanded set. A child item (attachment, note, annotation) is in scope when its parent is; a standalone attachment or note by its own collections. A collection is in scope when it is in the expanded set.

### D3 Reads filter at the source where Zotero can, and check membership everywhere
- `zotero_search_items`: query `/collections/{key}/items` (or `/top`) for each collection of the expanded set with the same search parameters, merge without duplicates, then sort and page in laboro. A `collection_key` argument must be in scope and narrows to it (and, as before, not its subcollections).
- `zotero_get_items`, `zotero_read_document` and the `laboro://attachments/…` and `laboro://items/…` resources: out-of-scope keys answer as not found.
- `zotero_list_collections`: the scoped collections are the roots; their subtrees as usual.
- `zotero_list_tags`: tags of the items in scope (the union of `/collections/{key}/tags`).
- `zotero_semantic_search` and the facets resource: an extra Qdrant condition `zotero.parent_item.collections` matches any key of the expanded set, combined with the agent's `filter` by `must`. Hits are then checked against live membership (one batched item lookup), because the payload reflects the last sync; a hit that left the scope is dropped.

### D4 Writes
Every write operation's target (item, note, attachment, collection, parent) must be in scope, else it fails as not found. `create_item`, `create_collection` and `zotero_lookup_identifier` with `add` file the new object into the first scoped collection unless the operation names collections that are all in scope (then those). Membership changes may not remove an item's last in-scope collection; collections may be reparented only within the scope, and a scoped root may not be moved or trashed.

### D5 What the agent learns
The server instructions gain one paragraph: the library is limited to a set of collections; everything outside it does not exist for this session; use the tools as usual. Collection names are not listed there (the agent sees them through `zotero_list_collections`).

## Risks

- One request per scoped collection for searches and tag lists; a scope with many subcollections makes those calls slower.
- Semantic search sees only items whose points were synced while in scope; items moved into the scope after the last sync are missing until `index sync`.

## Implementation notes

Where the implementation settles what the decisions leave open:

- A collection a write or a lookup names outside the scope fails as not found (D4's first rule) instead of being replaced by the first scoped collection.
- Membership writes (`update_collections`, a patch of `collections`) change only the in-scope part: an item keeps its collections outside the scope. Item summaries, `fields` and the `collections` facet list only collections in scope. A child made standalone is filed into the first scoped collection; reparenting to the top level is refused.
- `zotero_lookup_identifier` still checks the whole library for duplicates, so it never creates a second copy: a duplicate outside the scope is reported as `duplicate` without its key. `zotero_enrich_items` answers a key outside the scope as `no item matches`, like a missing key, and finds identifiers only among items in scope.
- `filters.include_trashed` is refused while scoped: the collection endpoints take no `includeTrashed`.
- With one collection in scope, searches and tag listings are paged by Zotero. With more, every page of each collection is read and the merge is sorted by Laboro: field values compared without case, the first creator's last name for `creator`, the parsed date for `date`, Zotero's default `dateModified` descending.
- Scoped tag listings read `/collections/{key}/items/tags` (tags of the collection's items): the local API does not serve `/collections/{key}/tags`.
- Semantic hits dropped by the membership check are not replaced, so a search may return fewer than `limit` hits.
- `zotero_get_items` reads each key once more to check it before its expansions, so an out-of-scope item leaves no warnings.
