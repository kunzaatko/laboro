## ADDED Requirements

### Requirement: MCP SHALL expose zotero_semantic_search
The MCP server SHALL expose `zotero_semantic_search`. Its input SHALL be:
- `query`: required, non-empty string.
- `limit`: 1–50, default 10.
- Optional filters: `item_keys` (array), `item_types` (array), `tags` (array, matches any), `collection_key`, `creator` (full-text), `year_from`, `year_to`.

It SHALL embed the query with the configured endpoint, query the `dense` vector of the configured collection with the filters combined by AND, and return hits ordered by score. The tool SHALL remain distinct from `zotero_search_items`.

#### Scenario: Filtered search
- **WHEN** a caller searches "transformer attention" with `year_from = 2020` and `tags = ["ml"]`
- **THEN** only chunks of items tagged `ml` with `year >= 2020` are returned

#### Scenario: Not configured
- **WHEN** `[embedding]` or `[qdrant]` is absent
- **THEN** the tool returns an error explaining which namespace to configure, and other tools keep working

#### Scenario: Collection missing
- **WHEN** the collection does not exist
- **THEN** the tool returns an error suggesting `zotero-mcp index sync --all`

### Requirement: Hits SHALL be self-describing
Each hit SHALL contain:
- `score`;
- `item_key`, `title`, `creators`, `year` and `item_type`;
- `attachment_key`;
- `heading_path`;
- `pages`;
- `text`.

The values come from the point payload without further Zotero requests, so that callers can cite and then fetch full items with `zotero_get_items`.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is
