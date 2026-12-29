## REMOVED Requirements

### Requirement: Read responses SHALL preserve Zotero version context
**Reason**: Laboro supplies versions on every write itself, so read results no longer carry the library context; pagination and truncation metadata stay in `page`, `next_offset` and `warnings`.
**Migration**: None for agents; clients that read `context` from read results must stop.

## MODIFIED Requirements

### Requirement: Read outputs SHALL use a common structured envelope
Every read tool SHALL return `summary`, `warnings` and `partial_failures` when not empty, and one primary field: `items` plus `page` for `zotero_search_items`, `items` for `zotero_get_items`, `collections` for `zotero_list_collections`, `tags` plus `page` for `zotero_list_tags`, `document` for `zotero_read_document`, whose `text` holds what was read. Read results SHALL NOT carry `context`.

#### Scenario: Caller reads a paginated search result
- **WHEN** `zotero_search_items` returns one page of matches without warnings
- **THEN** the structured output holds `summary`, `items` and `page` only

#### Scenario: Caller reads an attachment result
- **WHEN** `zotero_read_document` returns a part
- **THEN** `document` holds the attachment key, part, total characters, offset, `next_offset` when cut, and `text`

### Requirement: Attachment content retrieval SHALL be first-class
`zotero_read_document` SHALL read one `part` of an attachment: `outline`, `section`, `pages` (`{start, end}`, 1-based inclusive), `document` or `fulltext` (Zotero's full text). It SHALL share the implementation and output of the document resources. A key of a regular item SHALL read that item's first PDF attachment; no PDF is a graceful result, not an error. Instead of `attachment_key` and `part`, it SHALL accept a `uri`: any `laboro://` resource URI, read as `resources/read` would, with an image returned as image content.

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

### Requirement: Item results SHALL be summaries
Search results and `zotero_get_items` SHALL return one summary per item: key, citation key, title, creator summary, year, item type, DOI, collections (`key` and `name`), tag names, parent key of a child item, PDF attachments (key, title, page count when extracted, whether an extraction is cached, outline URI) and the `zotero://select` link. `include` SHALL add the full fields, notes, all attachment records and full text.

#### Scenario: Summary of a paper with a PDF
- **WHEN** an item with an extracted PDF attachment is returned
- **THEN** its summary lists the attachment key, `extracted = true`, its page count and `laboro://attachments/{key}/sections`

#### Scenario: Collection names
- **WHEN** an item is in collection `ABCD2345` named `Thesis`
- **THEN** its summary lists `{"key": "ABCD2345", "name": "Thesis"}`

#### Scenario: Full fields on request
- **WHEN** `zotero_get_items` is called with `include.fields = true`
- **THEN** each summary also carries the item's complete Zotero data

## ADDED Requirements

### Requirement: Tool schemas SHALL state their bounds
Input schemas SHALL carry the minimums and maximums the tools enforce: `limit` of search and tag listing 1 to 100, `pages.start` and `pages.end` at least 1. Schema descriptions SHALL describe inputs to the agent, not the implementation.

#### Scenario: Zero limit
- **WHEN** a client reads the input schema of `zotero_search_items`
- **THEN** `limit` has `minimum: 1` and `maximum: 100`
