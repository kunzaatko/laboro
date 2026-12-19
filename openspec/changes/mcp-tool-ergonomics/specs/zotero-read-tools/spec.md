## MODIFIED Requirements

### Requirement: MCP SHALL expose Zotero-native read tools
The system SHALL expose exactly five Zotero-native read tools for the active configured library: `zotero_search_items`, `zotero_get_items`, `zotero_list_collections`, `zotero_list_tags` and `zotero_read_document`. Their input schemas MUST NOT require `library_id`, `library_type`, user IDs or group IDs. There SHALL be no `ping` tool.

#### Scenario: Caller performs a native search
- **WHEN** a caller invokes `zotero_search_items`
- **THEN** the MCP accepts a domain-shaped search request for the active configured library rather than requiring library identity parameters

#### Scenario: Caller fetches enriched item records
- **WHEN** a caller invokes `zotero_get_items`
- **THEN** the MCP accepts one or more Zotero item keys in one call and returns an item summary for each

#### Scenario: Caller needs attachment content
- **WHEN** a caller invokes `zotero_read_document`
- **THEN** the MCP resolves the attachment for the active configured library without exposing Zotero transport routing details in the request

### Requirement: Read-tool inputs SHALL use explicit domain-shaped request objects
`zotero_search_items` SHALL take `query` (`text` required, `mode` an enum), `filters` (an object), `sort` (`field` an enum, `direction` `asc` or `desc`), `offset`, `limit` and `include`. `zotero_get_items` SHALL take a required, non-empty `item_keys` array and `include`. `include` SHALL hold explicit booleans or closed enums and SHALL NOT accept field names.

#### Scenario: Caller requests filtered search results
- **WHEN** a caller needs to combine search text, tags, collection scope and response expansions
- **THEN** the tool schema provides explicit query, filters and include sections instead of a flat unordered parameter bag

#### Scenario: Caller requests expanded item bundles
- **WHEN** a caller requests items together with full fields, notes, attachments or full text
- **THEN** the tool schema uses an explicit `include` section to request those expansions

### Requirement: Each read tool SHALL define concrete request fields
The tools SHALL reject unknown top-level fields. `zotero_search_items` filters: `collection_keys`, `tags_all`, `tags_any`, `item_types`, `include_trashed`; include: `fields`. `zotero_get_items` include: `fields`, `notes`, `attachments`, `fulltext` (`none`, `excerpt`, `full`). `zotero_list_collections`: `parent`, `include_trashed`. `zotero_list_tags`: `filters` (`prefix`, `collection_key`), `offset`, `limit`. `zotero_read_document`: `attachment_key`, `part`, `section`, `pages`, `offset`.

#### Scenario: Caller validates a search request
- **WHEN** a caller submits `zotero_search_items` with an unknown top-level key
- **THEN** the MCP rejects the request instead of ignoring the key

#### Scenario: Caller validates an attachment-content request
- **WHEN** a caller submits `zotero_read_document` with `part = "section"` and no `section`, or `part = "pages"` and no `pages`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

### Requirement: Attachment content retrieval SHALL be first-class
`zotero_read_document` SHALL read one `part` of an attachment: `outline`, `section`, `pages` (`{start, end}`, 1-based inclusive), `document`, `fulltext` (Zotero's full text) or `metadata` (the attachment record). It SHALL share the implementation and output of the document resources. A key of a regular item SHALL read that item's first PDF attachment; no PDF is a graceful result, not an error.

#### Scenario: Caller targets an attachment directly
- **WHEN** a caller reads `part = "section"`, `section = "2.1"` of an extracted attachment
- **THEN** the result is that section's Markdown with its subsection summaries, exactly as `laboro://attachments/{key}/sections/2.1` returns it

#### Scenario: Caller targets a parent item for attachment access
- **WHEN** a caller passes the key of a regular item with a PDF attachment
- **THEN** the tool reads that PDF and names its attachment key in the result

### Requirement: Read outputs SHALL use a common structured envelope
Every read tool SHALL return `summary`, `context` (`library.type`, `library.id`, `source`, `library_version` when available), `warnings` and `partial_failures`, and one primary field: `items` plus `page` for `zotero_search_items`, `items` for `zotero_get_items`, `collections` for `zotero_list_collections`, `tags` plus `page` for `zotero_list_tags`, `document` for `zotero_read_document`, whose text is a separate content block.

#### Scenario: Caller reads a paginated search result
- **WHEN** `zotero_search_items` returns one page of matches
- **THEN** the structured output includes `summary`, `context`, `items`, `page`, `warnings` and `partial_failures`

#### Scenario: Caller reads an attachment result
- **WHEN** `zotero_read_document` returns a part
- **THEN** the output holds the part's text and `summary`, `context`, `document` (attachment key, part, total characters, offset, `next_offset` when cut), `warnings` and `partial_failures`

## REMOVED Requirements

### Requirement: Search and list read tools SHALL support cursor-based pagination metadata
**Reason**: Opaque cursors gave models nothing to reason about and advanced by the requested limit, skipping results; collections are no longer paged.
**Migration**: Use `offset` and `limit` and continue with the returned `page.next_offset`; `zotero_list_collections` returns the whole tree.

## ADDED Requirements

### Requirement: Search and tag listing SHALL page by offset
`zotero_search_items` and `zotero_list_tags` SHALL accept `offset` (default 0) and `limit` (default 50, capped at 100) and return `page` with `offset`, `returned`, `total` when Zotero reports it, and `next_offset` = `offset + returned` while results remain, absent at the end.

#### Scenario: Limit above the cap
- **WHEN** a caller asks for `limit = 500` from offset 0 and 230 results exist
- **THEN** 100 results are returned with `total = 230` and `next_offset = 100`

#### Scenario: Last page
- **WHEN** a caller asks for offset 200 and 230 results exist
- **THEN** 30 results are returned and `next_offset` is absent

### Requirement: Item results SHALL be summaries
Search results and `zotero_get_items` SHALL return one summary per item: key, citation key, title, creator summary, year, item type, DOI, collection keys, tag names, parent key of a child item, PDF attachments (key, title, page count when extracted, whether an extraction is cached, outline URI) and the `zotero://select` link. `include` SHALL add the full fields, notes, all attachment records and full text.

#### Scenario: Summary of a paper with a PDF
- **WHEN** an item with an extracted PDF attachment is returned
- **THEN** its summary lists the attachment key, `extracted = true`, its page count and `laboro://attachments/{key}/sections`

#### Scenario: Full fields on request
- **WHEN** `zotero_get_items` is called with `include.fields = true`
- **THEN** each summary also carries the item's complete Zotero data

### Requirement: Collections SHALL be listed as one tree
`zotero_list_collections` SHALL return the library's collections as a tree in one call, each node with key, name, parent key, item count and children, without paging. `parent` SHALL return that collection's subtree and reject an unknown key. `include_trashed` SHALL be sent to Zotero.

#### Scenario: Whole tree
- **WHEN** the library has 150 collections nested three deep
- **THEN** one call returns all 150 as nested nodes

#### Scenario: Subtree
- **WHEN** a caller passes `parent` = the key of a collection with two subcollections
- **THEN** the result is that collection with its two children
