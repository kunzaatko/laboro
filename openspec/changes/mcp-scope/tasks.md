## 1. Scope resolution

- [ ] 1.1 `laboro mcp --scope` (repeatable) and `LABORO_MCP_SCOPE`; resolve keys and unique names; fail the start on unknown or ambiguous names
- [ ] 1.2 Expanded set (with descendants), cached 30 s; membership checks for items (via parent) and collections

## 2. Reads

- [ ] 2.1 `zotero_search_items` across the expanded set, merged, sorted and paged in laboro; `collection_key` must be in scope
- [ ] 2.2 `zotero_get_items`, `zotero_read_document` and the attachment and item resources: out of scope is not found
- [ ] 2.3 `zotero_list_collections` rooted at the scope; `zotero_list_tags` from the scoped collections
- [ ] 2.4 `zotero_semantic_search` and facets: collection condition plus a live membership check of the hits

## 3. Writes

- [ ] 3.1 Every write target in scope; new items and collections filed into the scope; scoped roots stay put
- [ ] 3.2 `zotero_lookup_identifier` (add) and `zotero_enrich_items` within the scope

## 4. Surface

- [ ] 4.1 The instructions paragraph when scoped
- [ ] 4.2 Docs: the MCP page (flag, variable, behaviour)
- [ ] 4.3 Tests: membership, search merge and paging, not-found for out-of-scope keys, write filing, semantic-search filter
