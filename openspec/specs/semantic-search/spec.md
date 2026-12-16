# semantic-search Specification

## Purpose

TBD - created by archiving change simplify-semantic-index-mvp. Update Purpose after archive.

## Requirements

### Requirement: MCP SHALL expose zotero_semantic_search
The MCP server SHALL expose `zotero_semantic_search`. It SHALL retrieve chunks of the configured collection in the requested search mode, with all filters combined by AND, and return hits ordered by score. The tool SHALL remain distinct from `zotero_search_items`.

#### Scenario: Input
- **WHEN** the tool is called
- **THEN** `query` is required and non-empty, and `limit` is 1–50 with default 10
- **AND** the optional filters are `item_keys`, `item_types`, `tags` (matches any), `collection_key`, `creator` (full-text), `year_from` and `year_to`
- **AND** the optional `mode` is one of `dense`, `hybrid` or `keyword`, and defaults to `[search].mode`

#### Scenario: Filtered search
- **WHEN** a caller searches "transformer attention" with `year_from = 2020` and `tags = ["ml"]`
- **THEN** only chunks of items tagged `ml` with `year >= 2020` are returned, in every mode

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
- `score`, whose meaning depends on the mode (cosine similarity, BM25 score or fused score) and which compares only within one response;
- `item_key`, `title`, `creators`, `year` and `item_type`;
- `attachment_key`;
- `heading_path`;
- `pages`;
- `text`;
- `references`, the resolved cross-references of the chunk as `{kind, label, page, text}`, omitted when empty.

The values come from the point payload without further Zotero requests.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page
- **THEN** the hit's `references` contains that equation's label, page and LaTeX

### Requirement: Search modes SHALL combine dense and BM25 retrieval
The searcher SHALL support three modes:
- `dense` embeds the query, with the query prefix, and queries the `dense` vector.
- `keyword` runs a BM25 text query, without the query prefix, against the full-text index on `chunk.text`.
- `hybrid` prefetches both with `max(candidates, limit)` results each and fuses them with the configured fusion.

The filter SHALL apply to every prefetch and to the fused query.

#### Scenario: Notation query
- **WHEN** a caller searches "g_ij kinetic orders" in `hybrid` mode
- **THEN** chunks containing the tokens `g`, `ij`, `kinetic` and `order` can rank even when their dense similarity is low

#### Scenario: Fusion choice
- **WHEN** `fusion = "rrf"` with `rrf_k = 60`
- **THEN** the fused query uses reciprocal rank fusion with k = 60, and with `fusion = "dbsf"` it uses distribution-based score fusion

#### Scenario: Filtered hybrid search
- **WHEN** a hybrid search filters on `item_keys = ["ABCD2345"]`
- **THEN** both prefetches and the fused result contain only chunks of that item

### Requirement: Keyword and hybrid search SHALL require Qdrant 1.20
Before the first keyword or hybrid query, the searcher SHALL read the Qdrant server version. If it is older than 1.20, the query SHALL fail with an error that names the version and suggests `[search].mode = "dense"` or upgrading. A query that fails because the text index is missing or does not score SHALL suggest running `zotero-mcp index sync`.

#### Scenario: Old server
- **WHEN** the server is 1.19.0 and the mode is `hybrid`
- **THEN** the search fails naming version 1.19.0, and a `dense` search on the same server succeeds

#### Scenario: Collection not synced since the upgrade
- **WHEN** the server is 1.20.3 but the `chunk.text` index does not score
- **THEN** the error suggests `zotero-mcp index sync`
