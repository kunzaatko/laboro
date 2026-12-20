## MODIFIED Requirements

### Requirement: Each read tool SHALL define concrete request fields
The tools SHALL reject unknown top-level fields. `zotero_search_items` filters: `collection_key`, `tags_all`, `tags_any`, `item_types`, `include_trashed`; include: `fields`. `zotero_get_items` include: `fields`, `notes`, `attachments`, `fulltext` (`none`, `excerpt`, `full`). `zotero_list_collections`: `parent`, `include_trashed`. `zotero_list_tags`: `filters` (`prefix`, `collection_key`), `offset`, `limit`. `zotero_read_document`: `attachment_key`, `part`, `section`, `pages`, `offset`.

#### Scenario: Caller validates a search request
- **WHEN** a caller submits `zotero_search_items` with an unknown top-level key
- **THEN** the MCP rejects the request instead of ignoring the key

#### Scenario: Caller validates an attachment-content request
- **WHEN** a caller submits `zotero_read_document` with `part = "section"` and no `section`, or `part = "pages"` and no `pages`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

## ADDED Requirements

### Requirement: Read options SHALL reach Zotero
Every accepted read-tool option SHALL be sent to Zotero as a query parameter or endpoint. A combination Zotero cannot answer SHALL be rejected as invalid parameters: `include_trashed` with `collection_key` in `zotero_search_items`, and `prefix` with `collection_key` in `zotero_list_tags`.

#### Scenario: Trashed items of a collection
- **WHEN** `zotero_search_items` is called with `filters = {"collection_key": "ABCD2345", "include_trashed": true}`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

#### Scenario: Tags of a collection by prefix
- **WHEN** `zotero_list_tags` is called with `filters = {"prefix": "ml", "collection_key": "ABCD2345"}`
- **THEN** the MCP rejects the request as invalid parameters before reading anything
