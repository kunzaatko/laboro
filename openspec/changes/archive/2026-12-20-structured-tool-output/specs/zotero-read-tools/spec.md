## ADDED Requirements

### Requirement: Tool results SHALL be structured content with an output schema
Every MCP tool SHALL declare an `outputSchema` derived from its result type and SHALL return its result as `structuredContent` conforming to that schema. `content` SHALL hold the same result as one JSON text block; for `zotero_read_document`, that copy SHALL leave out `document.text` and SHALL be followed by the text as a Markdown block.

#### Scenario: Client reads a tool result
- **WHEN** a tool call succeeds
- **THEN** `structuredContent` holds the result, it validates against the tool's `outputSchema`, and `content` holds the same result as JSON text

#### Scenario: Client reads a document part
- **WHEN** `zotero_read_document` returns a part
- **THEN** `structuredContent.document.text` holds the part's Markdown, and `content` holds the JSON without the text followed by the Markdown

## MODIFIED Requirements

### Requirement: Read responses SHALL preserve Zotero version context
Every read tool SHALL return structured output that preserves relevant Zotero version context and execution context needed by downstream write or synchronization flows.

At minimum, read-tool outputs SHALL include:

- a short text summary in the result,
- the active library identity,
- the backend source used for the read,
- the most relevant Zotero version context available for the response, and
- warnings or truncation metadata when the full requested result cannot be returned.

#### Scenario: Read response includes version information
- **WHEN** a read operation returns a Zotero object or collection result with version headers or version fields
- **THEN** the MCP includes that version context in the structured response context rather than discarding it

#### Scenario: Read result is paginated or truncated
- **WHEN** a search or list operation cannot return the entire logical result in one response
- **THEN** the MCP returns pagination or truncation metadata and does not silently omit the extra results

### Requirement: Read outputs SHALL use a common structured envelope
Every read tool SHALL return `summary`, `context` (`library.type`, `library.id`, `source`, `library_version` when available), `warnings` and `partial_failures`, and one primary field: `items` plus `page` for `zotero_search_items`, `items` for `zotero_get_items`, `collections` for `zotero_list_collections`, `tags` plus `page` for `zotero_list_tags`, `document` for `zotero_read_document`, whose `text` holds the part's Markdown.

#### Scenario: Caller reads a paginated search result
- **WHEN** `zotero_search_items` returns one page of matches
- **THEN** the structured output includes `summary`, `context`, `items`, `page`, `warnings` and `partial_failures`

#### Scenario: Caller reads an attachment result
- **WHEN** `zotero_read_document` returns a part
- **THEN** the output holds `summary`, `context`, `document` (attachment key, part, total characters, offset, `next_offset` when cut, `text`), `warnings` and `partial_failures`
