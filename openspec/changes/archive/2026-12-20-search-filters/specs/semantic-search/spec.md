## MODIFIED Requirements

### Requirement: MCP SHALL expose zotero_semantic_search
The MCP server SHALL expose `zotero_semantic_search`. It SHALL run the requested retrieval profile, restricted by its `filter` and the bibliography exclusion, and return hits in the profile's order. The tool SHALL remain distinct from `zotero_search_items`.

#### Scenario: Input
- **WHEN** the tool is called
- **THEN** `query` is required and non-empty, and `limit` is 1–50 with default 10
- **AND** the optional `filter` is a filter object (see the filter requirements) and `include_bibliography` a boolean; the former inputs `item_keys`, `item_types`, `tags`, `collection_key`, `creator`, `year_from` and `year_to` are not accepted
- **AND** the optional `profile` is one of the configured profile names, listed in the input schema, and defaults to `[retrieval].default`

#### Scenario: Filtered search
- **WHEN** a caller searches "transformer attention" with `filter = {"must": [{"key": "year", "range": {"gte": 2020}}, {"key": "tags", "match": {"value": "ml"}}]}`
- **THEN** only points of items tagged `ml` with `year >= 2020` are returned, in every profile

#### Scenario: Not configured
- **WHEN** no index or retrieval profile is configured
- **THEN** the tool returns an error explaining what must be configured, and other tools keep working

#### Scenario: Collection missing
- **WHEN** the profile's collection does not exist
- **THEN** the tool returns an error suggesting `laboro index sync --all --index NAME`

## ADDED Requirements

### Requirement: Search filters SHALL use Qdrant's filter structure
`filter` SHALL accept `must`, `should` and `must_not` (arrays of conditions) and `min_should` (`{conditions, min_count}`). A condition SHALL be a nested filter or `{key, match | range | is_empty}` with `match` of `value`, `any`, `except` or `text`, and `range` of `gt`, `gte`, `lt`, `lte`. Nesting SHALL be at most 3 deep with at most 32 conditions in all.

#### Scenario: Excluding a tag
- **WHEN** `filter = {"must_not": [{"key": "tags", "match": {"value": "survey"}}]}`
- **THEN** no hit belongs to an item tagged `survey`

#### Scenario: Too deep
- **WHEN** a filter nests four levels deep
- **THEN** the tool returns an error naming the depth limit and nothing is sent to Qdrant

### Requirement: Filter fields SHALL come from one table
Keys SHALL be the field names of one table in code, each with a type (keyword, keyword list, integer, datetime, full text), payload paths and point levels: `item_key`, `attachment_key`, `item_type`, `tags`, `collections`, `creators`, `year`, `date_added`, `title`, `publication`, `section`, `page`. A field with several paths SHALL match when any path matches.

#### Scenario: Publication
- **WHEN** a filter matches `publication` with text `vision`
- **THEN** items whose `publicationTitle`, `proceedingsTitle` or `bookTitle` contains the word match

#### Scenario: Payload path as key
- **WHEN** a filter uses the key `zotero.parent_item.year`
- **THEN** the tool returns an error listing the field names

### Requirement: Invalid filters SHALL be rejected with the reason
A condition that does not fit its field's type SHALL fail the search with an error naming the condition's position in the filter, the field, its type and the conditions it accepts; Qdrant SHALL never receive an unchecked filter.

#### Scenario: Text match on an integer
- **WHEN** `filter.must[1]` is `{"key": "year", "match": {"text": "2020"}}`
- **THEN** the error names `filter.must[1]`, `year`, the type integer and `range` or `match.value`

#### Scenario: Date range
- **WHEN** a filter has `{"key": "date_added", "range": {"gte": "2026-12-01T00:00:00Z"}}`
- **THEN** only items added since 1 December 2026 match
