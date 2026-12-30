## MODIFIED Requirements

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

### Requirement: Tool results SHALL be structured content with an output schema
Every MCP tool SHALL declare an `outputSchema` derived from its result type and SHALL return its result as `structuredContent` conforming to that schema. `content` SHALL hold the same result as one JSON text block, except for `zotero_read_document`, whose `content` SHALL hold only the text read (and an image read as image content). Zotero's own nested records (`fields`, `notes`, `attachments`, `fulltext`) SHALL be described as plain JSON objects, not expanded field by field.

#### Scenario: Client reads a tool result
- **WHEN** a tool call succeeds
- **THEN** `structuredContent` holds the result, it validates against the tool's `outputSchema`, and `content` holds the same result as JSON text

#### Scenario: Client reads a document part
- **WHEN** `zotero_read_document` returns a part
- **THEN** `structuredContent.document.text` holds the part's Markdown, and `content` holds only that Markdown
