# semantic-search Specification

## Purpose

TBD - created by archiving change simplify-semantic-index-mvp. Update Purpose after archive.

## Requirements

### Requirement: MCP SHALL expose zotero_semantic_search
The MCP server SHALL expose `zotero_semantic_search`. It SHALL embed the query with the configured endpoint, query the `dense` vector of the configured collection with all filters combined by AND, and return hits ordered by score. The tool SHALL remain distinct from `zotero_search_items`.

#### Scenario: Input
- **WHEN** the tool is called
- **THEN** `query` is required and non-empty, and `limit` is 1–50 with default 10
- **AND** the optional filters are `item_keys`, `item_types`, `tags` (matches any), `collection_key`, `creator` (full-text), `year_from` and `year_to`

#### Scenario: Filtered search
- **WHEN** a caller searches "transformer attention" with `year_from = 2020` and `tags = ["ml"]`
- **THEN** only chunks of items tagged `ml` with `year >= 2020` are returned

#### Scenario: Not configured
- **WHEN** `[embedding]` is absent
- **THEN** the tool returns an error explaining that `[embedding]` must be configured, and other tools keep working

#### Scenario: Collection missing
- **WHEN** the collection does not exist
- **THEN** the tool returns an error suggesting `zotero-mcp index sync --all`

### Requirement: Bibliography chunks SHALL be excluded by default
The tool SHALL add the condition `chunk.bibliography == true` as a `must_not` to every query unless the optional input `include_bibliography` (boolean, default false) is true.

#### Scenario: Conceptual question
- **WHEN** a caller searches without `include_bibliography`
- **THEN** chunks marked `chunk.bibliography: true` are not returned, and chunks without the marker still match

#### Scenario: Reference lookup
- **WHEN** a caller sets `include_bibliography = true`
- **THEN** no bibliography condition is added to the query

### Requirement: Hits SHALL be self-describing
Each hit SHALL contain:
- `score`;
- `item_key`, `title`, `creators`, `year` and `item_type`;
- `attachment_key`;
- `heading_path`;
- `pages`;
- `text`;
- `references`, the resolved cross-references of the chunk as `{kind, label, page, text}`, omitted when empty.

The values come from the point payload without further Zotero requests, so that callers can cite and then fetch full items with `zotero_get_items`.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page
- **THEN** the hit's `references` contains that equation's label, page and LaTeX
