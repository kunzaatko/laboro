## Why

The model can narrow a semantic search only through six fixed inputs (`item_keys`, `item_types`, `tags`, `collection_key`, `creator`, `year_from`/`year_to`), each a single condition ANDed with the others. It cannot exclude a tag, combine alternatives, ask for papers added this month, a journal, or passages in the Results sections. Qdrant's filter structure expresses all of that, and models know it.

## What Changes

- **BREAKING (MCP):** `zotero_semantic_search` replaces the fixed filter inputs with one `filter`: Qdrant's filter structure (`must`, `should`, `must_not`, `min_should`, nested filters) over named fields, with `match` (`value`, `any`, `except`, `text`), `range` and `is_empty` conditions. `include_bibliography` stays.
- **Named fields** from one table in code (name, type, payload paths, point levels): `item_key`, `attachment_key`, `item_type`, `tags`, `collections`, `creators`, `year`, and the new `date_added`, `title`, `publication`, `section` and `page`. The table drives validation, payload indexes and documentation.
- **Validation** before Qdrant sees the filter: unknown fields, conditions that do not fit the field's type, too deep or too large filters are tool errors that name the problem.
- **Documentation:** `laboro://docs/semantic/filtering` is regenerated from the table: structure, operators per type, fields, where values come from, examples and caveats.
- **Facets:** `laboro://search/facets/{field}{?profile}` lists the values of a keyword or integer field present in a profile's index, with counts.
- **CLI:** `laboro index search --filter JSON`.
- New payload indexes on existing fields; no new payload fields.

## Capabilities

### Modified Capabilities
- `semantic-search`: the `filter` input, its grammar and validation.
- `semantic-point-payload`: payload indexes for the new filter fields.
- `mcp-resources`: the filtering documentation and the facets template.
- `semantic-index-sync`: `index search --filter`.

## Impact

- `src/semantic/search.rs` (filter types, validation, conversion), a filter-field table next to `PAYLOAD_INDEXES` in `src/semantic/qdrant.rs`, `src/semantic/docs.rs`, `src/delivery/mcp/` (tool input, resources, snapshots), `src/delivery/cli.rs`, docs (`docs/search.md`, `docs/mcp-clients.md`).
- Existing collections get the new payload indexes at the next `index sync`; nothing is re-embedded.
