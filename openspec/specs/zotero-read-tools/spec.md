# Zotero Read Tools Specification

## Purpose

Define the MCP read tools for Zotero-native retrieval and search that use the local Zotero API, and the integration-test infrastructure that validates end-to-end read behavior against a seeded Zotero read test collection.

This capability is distinct from semantic retrieval (Qdrant-backed search); the two search modes are not merged.

## Requirements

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

### Requirement: Native search SHALL remain distinct from semantic search
The system SHALL treat Zotero-native metadata and full-text-oriented search as a capability distinct from semantic retrieval.

`zotero_search_items` SHALL execute only against Zotero-native retrieval behavior and MUST NOT delegate ranking or retrieval to the semantic-search capability.

#### Scenario: Caller invokes the native search tool
- **WHEN** a caller performs a metadata or Zotero-native full-text search through `zotero_search_items`
- **THEN** the MCP executes that request without consulting the semantic vector backend

#### Scenario: Caller needs semantic retrieval
- **WHEN** a caller requires embedding-based or semantic-search behavior
- **THEN** the MCP directs the caller to the separate semantic-search capability rather than merging the two search modes

### Requirement: Read-tool inputs SHALL use explicit domain-shaped request objects
`zotero_search_items` SHALL take `query` (`text` required, `mode` an enum), `filters` (an object), `sort` (`field` an enum, `direction` `asc` or `desc`), `offset`, `limit` and `include`. `zotero_get_items` SHALL take a required, non-empty `item_keys` array and `include`. `include` SHALL hold explicit booleans or closed enums and SHALL NOT accept field names.

#### Scenario: Caller requests filtered search results
- **WHEN** a caller needs to combine search text, tags, collection scope and response expansions
- **THEN** the tool schema provides explicit query, filters and include sections instead of a flat unordered parameter bag

#### Scenario: Caller requests expanded item bundles
- **WHEN** a caller requests items together with full fields, notes, attachments or full text
- **THEN** the tool schema uses an explicit `include` section to request those expansions

### Requirement: Each read tool SHALL define concrete request fields
The tools SHALL reject unknown top-level fields. `zotero_search_items` filters: `collection_key`, `tags_all`, `tags_any`, `item_types`, `include_trashed`; include: `fields`. `zotero_get_items` include: `fields`, `notes`, `attachments`, `fulltext` (`none`, `excerpt`, `full`). `zotero_list_collections`: `parent`, `include_trashed`. `zotero_list_tags`: `filters` (`prefix`, `collection_key`), `offset`, `limit`. `zotero_read_document`: `attachment_key`, `part`, `section`, `pages`, `offset`.

#### Scenario: Caller validates a search request
- **WHEN** a caller submits `zotero_search_items` with an unknown top-level key
- **THEN** the MCP rejects the request instead of ignoring the key

#### Scenario: Caller validates an attachment-content request
- **WHEN** a caller submits `zotero_read_document` with `part = "section"` and no `section`, or `part = "pages"` and no `pages`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

### Requirement: Attachment content retrieval SHALL be first-class
`zotero_read_document` SHALL read one `part` of an attachment: `outline`, `section`, `pages` (`{start, end}`, 1-based inclusive), `figures`, `document` or `fulltext` (Zotero's full text). It SHALL share the implementation and output of the document resources. A key of a regular item SHALL read that item's first PDF attachment; no PDF is a graceful result, not an error. Instead of `attachment_key` and `part`, it SHALL accept a `uri`: any `laboro://` resource URI, read as `resources/read` would, with an image returned as image content. A `pages` read SHALL return the whole pages from `start` that fit one response and name the next page to read; only a single page longer than the response limit SHALL be cut by characters, continued with `offset`.

#### Scenario: Caller targets an attachment directly
- **WHEN** a caller reads `part = "section"`, `section = "2.1"` of an extracted attachment
- **THEN** the result is that section's Markdown with its subsection summaries, exactly as `laboro://attachments/{key}/sections/2.1` returns it

#### Scenario: Caller targets a parent item for attachment access
- **WHEN** a caller passes the key of a regular item with a PDF attachment
- **THEN** the tool reads that PDF and names its attachment key in the result

#### Scenario: Caller passes a URI
- **WHEN** a caller passes `uri = "laboro://docs/semantic/filtering"`
- **THEN** `document.text` holds that resource's Markdown and `document.uri` names it

#### Scenario: Caller passes both forms
- **WHEN** a caller passes `uri` with `attachment_key` or `part`
- **THEN** the call is rejected as invalid

#### Scenario: Pages longer than one response
- **WHEN** a caller reads pages 3 to 9 and only pages 3 to 5 fit the response limit
- **THEN** the text holds pages 3, 4 and 5 whole, `document.pages` is `{start: 3, end: 5}` and `document.next_page` is 6
- **AND** no page's text is split between two responses

#### Scenario: Figures of an attachment
- **WHEN** a caller reads `part = "figures"`
- **THEN** the text lists every figure and table with its page, caption and image URI, and no body text

### Requirement: Read outputs SHALL use a common structured envelope
Every read tool SHALL return `summary`, `warnings` and `partial_failures` when not empty, and one primary field: `items` plus `page` for `zotero_search_items`, `items` for `zotero_get_items`, `collections` for `zotero_list_collections`, `tags` plus `page` for `zotero_list_tags`, `document` for `zotero_read_document`, whose `text` holds what was read. Read results SHALL NOT carry `context`.

#### Scenario: Caller reads a paginated search result
- **WHEN** `zotero_search_items` returns one page of matches without warnings
- **THEN** the structured output holds `summary`, `items` and `page` only

#### Scenario: Caller reads an attachment result
- **WHEN** `zotero_read_document` returns a part
- **THEN** `document` holds the attachment key, part, total characters, offset, `next_offset` when cut, and `text`

### Requirement: Read tools SHALL prefer local reads and fall back to authenticated remote reads
The system SHALL route Zotero-native read tools through a shared read-service selection policy that selects one backend per request: it prefers a validated enabled local Zotero API path, otherwise selects an authenticated enabled web API path, and fails explicitly when neither usable path exists. It SHALL NOT retry an operation through the alternative backend after the selected backend returns an operation-level error.

The structured `context.source` field in every read-tool result SHALL identify the actual backend used for the completed request.

#### Scenario: Local API is available for a read request
- **WHEN** a caller invokes any Zotero-native read tool and the enabled local Zotero API has passed its health check
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`

#### Scenario: Local API is unavailable and authenticated remote access exists
- **WHEN** a caller invokes any Zotero-native read tool, no validated enabled local API path exists, and authenticated enabled remote access exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: No usable read backend exists
- **WHEN** a caller invokes any Zotero-native read tool and neither a validated enabled local API path nor an authenticated enabled remote API path is usable
- **THEN** the MCP returns an actionable internal error without a successful structured tool-result envelope instead of silently selecting an unauthenticated or unsupported path

#### Scenario: Selected local request fails
- **WHEN** a validated enabled local API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the local operation error and SHALL NOT retry that operation through the web API

#### Scenario: Selected remote request fails
- **WHEN** an authenticated enabled remote API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the remote operation error and SHALL NOT retry that operation through the local API

#### Scenario: Local transport is disabled
- **WHEN** local transport is disabled and an authenticated enabled remote API path exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: Remote transport is disabled
- **WHEN** remote transport is disabled and a validated enabled local API path exists
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`

### Requirement: Search and tag listing SHALL page by offset
`zotero_search_items` and `zotero_list_tags` SHALL accept `offset` (default 0) and `limit` (default 50, capped at 100) and return `page` with `offset`, `returned`, `total` when Zotero reports it, and `next_offset` = `offset + returned` while results remain, absent at the end.

#### Scenario: Limit above the cap
- **WHEN** a caller asks for `limit = 500` from offset 0 and 230 results exist
- **THEN** 100 results are returned with `total = 230` and `next_offset = 100`

#### Scenario: Last page
- **WHEN** a caller asks for offset 200 and 230 results exist
- **THEN** 30 results are returned and `next_offset` is absent

### Requirement: Item results SHALL be summaries
Search results and `zotero_get_items` SHALL return one summary per item: key, citation key, title, creator summary, year, item type, DOI, collections (`key` and `name`), tag names, parent key of a child item, PDF attachments (key, title, page count when extracted, whether an extraction is cached, outline URI) and the `zotero://select` link. `include.fields` SHALL add the item's Zotero data: all of it for `true`, only the named fields for a list. `zotero_get_items` `include` SHALL also add notes, all attachment records and full text; search results SHALL NOT carry or describe these.

#### Scenario: Summary of a paper with a PDF
- **WHEN** an item with an extracted PDF attachment is returned
- **THEN** its summary lists the attachment key, `extracted = true`, its page count and `laboro://attachments/{key}/sections`

#### Scenario: Collection names
- **WHEN** an item is in collection `ABCD2345` named `Thesis`
- **THEN** its summary lists `{"key": "ABCD2345", "name": "Thesis"}`

#### Scenario: Full fields on request
- **WHEN** `zotero_get_items` is called with `include.fields = true`
- **THEN** each summary also carries the item's complete Zotero data

#### Scenario: Selected fields
- **WHEN** `zotero_get_items` is called with `include.fields = ["volume", "pages"]`
- **THEN** each summary's `fields` holds only those of the two the item has

### Requirement: Collections SHALL be listed as one tree
`zotero_list_collections` SHALL return the library's collections as a tree in one call, each node with key, name, parent key, item count and children, without paging. `parent` SHALL return that collection's subtree and reject an unknown key. `include_trashed` SHALL be sent to Zotero.

#### Scenario: Whole tree
- **WHEN** the library has 150 collections nested three deep
- **THEN** one call returns all 150 as nested nodes

#### Scenario: Subtree
- **WHEN** a caller passes `parent` = the key of a collection with two subcollections
- **THEN** the result is that collection with its two children

### Requirement: Read options SHALL reach Zotero
Every accepted read-tool option SHALL be sent to Zotero as a query parameter or endpoint. A combination Zotero cannot answer SHALL be rejected as invalid parameters: `include_trashed` with `collection_key` in `zotero_search_items`, and `prefix` with `collection_key` in `zotero_list_tags`.

#### Scenario: Trashed items of a collection
- **WHEN** `zotero_search_items` is called with `filters = {"collection_key": "ABCD2345", "include_trashed": true}`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

#### Scenario: Tags of a collection by prefix
- **WHEN** `zotero_list_tags` is called with `filters = {"prefix": "ml", "collection_key": "ABCD2345"}`
- **THEN** the MCP rejects the request as invalid parameters before reading anything

### Requirement: Tool results SHALL be structured content with an output schema
Every MCP tool SHALL declare an `outputSchema` derived from its result type and SHALL return its result as `structuredContent` conforming to that schema. `content` SHALL hold the same result as one JSON text block, except for `zotero_read_document`, whose `content` SHALL hold only the text read (and an image read as image content). Zotero's own nested records (`fields`, `notes`, `attachments`, `fulltext`) SHALL be described as plain JSON objects, not expanded field by field.

#### Scenario: Client reads a tool result
- **WHEN** a tool call succeeds
- **THEN** `structuredContent` holds the result, it validates against the tool's `outputSchema`, and `content` holds the same result as JSON text

#### Scenario: Client reads a document part
- **WHEN** `zotero_read_document` returns a part
- **THEN** `structuredContent.document.text` holds the part's Markdown, and `content` holds only that Markdown

### Requirement: Tool failures SHALL be error results
A failure of a known tool SHALL be a tool result with `isError` and a text saying what failed and, when only the user can fix it, that. A call to an unknown tool SHALL stay a protocol error. A semantic search that the provider rate-limited through all retries SHALL say so and that it would have run without the limit.

#### Scenario: Rate-limited search
- **WHEN** the reranker answers 429 to every attempt of a search
- **THEN** the result has `isError` and says the provider rate-limited the search and that it would have run otherwise

#### Scenario: Unknown tool
- **WHEN** a client calls a tool the server does not have
- **THEN** the answer is a JSON-RPC error

### Requirement: Every tool SHALL carry MCP annotations
Every tool SHALL carry a `title` and the hints for its worst case: the read tools `readOnlyHint` true; the item, collection and attachment write tools `destructiveHint` true and `idempotentHint` false; `zotero_lookup_identifier` `destructiveHint` false and `idempotentHint` false; `zotero_enrich_items` `destructiveHint` false and `idempotentHint` true. `openWorldHint` SHALL be true only for the tools that call the translation server.

#### Scenario: Client asks before trashing
- **WHEN** a client lists the tools
- **THEN** `zotero_write_items` reports `destructiveHint: true` and `zotero_get_items` `readOnlyHint: true`

### Requirement: Tool schemas SHALL state their bounds
Input schemas SHALL carry the minimums and maximums the tools enforce: `limit` of search and tag listing 1 to 100, `pages.start` and `pages.end` at least 1. Schema descriptions SHALL describe inputs to the agent, not the implementation.

#### Scenario: Zero limit
- **WHEN** a client reads the input schema of `zotero_search_items`
- **THEN** `limit` has `minimum: 1` and `maximum: 100`
