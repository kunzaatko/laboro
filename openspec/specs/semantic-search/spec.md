# semantic-search Specification

## Purpose

Define semantic search over the indexes: the `zotero_semantic_search` MCP tool and its CLI counterpart, retrieval profiles compiled to Qdrant queries with optional reranking, and hits that describe and link their source.

## Requirements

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

### Requirement: Bibliography chunks SHALL be excluded by default
The tool SHALL add the condition `chunk.bibliography == true` as a `must_not` to every query unless the optional input `include_bibliography` (boolean, default false) is true.

#### Scenario: Conceptual question
- **WHEN** a caller searches without `include_bibliography`
- **THEN** chunks marked `chunk.bibliography: true` are not returned, and chunks without the marker still match

#### Scenario: Reference lookup
- **WHEN** a caller sets `include_bibliography = true`
- **THEN** no bibliography condition is added to the query

### Requirement: Hits SHALL be self-describing
A search response SHALL list its hits in score order and, once per response, the metadata of their items in `items`, keyed by item key: `title`, `creators`, `year`, `item_type`, `DOI` and `citation_key`, each when present. Each hit SHALL contain `score` (from the profile's last stage, comparable only within one response), `level` and `item_key`. Chunk hits SHALL add `attachment_key`, `heading_path`, `pages`, `text`, `references` (omitted when empty, and over MCP unless `detail = "full"`) and, over MCP, `section`; document hits SHALL add `abstract` and, over MCP, `attachments`. The values come from the point payload without Zotero requests.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` names an entry of `items` with the item's title, creators, year, DOI and citation key, and its `pages` identify where the passage is

#### Scenario: Several hits of one item
- **WHEN** three hits come from one item
- **THEN** the item's metadata appears once, in `items`

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page and the search asks for `detail = "full"`
- **THEN** the hit's `references` contains that equation's label, page and LaTeX

#### Scenario: Document hit
- **WHEN** a profile retrieves document points
- **THEN** each hit has `level = "document"` and the abstract, and no pages or text
- **AND** over MCP it lists the item's PDF attachments with their outline URIs

### Requirement: Hits SHALL carry Zotero desktop links
Each hit SHALL include `links` from the point payload: `item`, `pdf` and `pages`. The server instructions SHALL tell the model that these links open in Zotero desktop and are the way to cite a passage to the user, and that `laboro://` resources are read through MCP.

#### Scenario: Citing a passage
- **WHEN** a hit comes from page 4 of attachment `ATT12345`
- **THEN** its `links.pages` contains `zotero://open-pdf/library/items/ATT12345?page=4`

### Requirement: Profiles SHALL compile to one Qdrant query
A profile SHALL run as one Query API request: each prefetch queries its vector (dense branches embed the query with their endpoint's `query_prefix`; `bm25` branches send the raw query), restricted to its level and the filters, with `max(candidates, limit)` results; several branches are fused, and the fused result is returned in fused order without grouping. A `documents` stage SHALL first query the document vector and restrict the main query to the returned items.

#### Scenario: Hybrid profile
- **WHEN** a profile prefetches `body` (dense) and `keywords` (bm25) with RRF
- **THEN** one query with two prefetches and RRF fusion is sent, and the query is embedded once

#### Scenario: Papers first
- **WHEN** a profile has `documents = { vector = "paper", candidates = 10 }`
- **THEN** only chunks of the ten best-matching items are returned

### Requirement: Rerank SHALL reorder the fused candidates
With `rerank`, the profile's top `candidates` SHALL be sent to the reranker with the query, and the hits SHALL be the reranker's top `limit` in its order, with its score. A reranker failure SHALL fail the search.

#### Scenario: Reranked hybrid
- **WHEN** a hybrid profile reranks 50 candidates and the caller asks for 10
- **THEN** the reranker receives 50 documents and the 10 hits are in the reranker's order

### Requirement: A relevance threshold SHALL filter reranked hits
A reranked profile SHALL drop hits whose reranker score is below its threshold: the profile's `rerank.min_relevance`, else the reranker's `min_relevance`, else none. When no hit remains, the search SHALL succeed with no hits and a summary naming the threshold and the profile.

#### Scenario: Weak candidates
- **WHEN** a profile reranks with `min_relevance = 0.4` and the reranker scores the candidates 0.8, 0.5 and 0.2
- **THEN** the search returns the two hits scoring 0.8 and 0.5

#### Scenario: Nothing relevant
- **WHEN** every candidate scores below the threshold
- **THEN** the search returns no hits and says that no passage reached relevance 0.4 with that profile

#### Scenario: Profile override
- **WHEN** a reranker sets `min_relevance = 0.3` and a profile using it sets `min_relevance = 0.5`
- **THEN** that profile drops hits below 0.5 and other profiles using the reranker drop hits below 0.3

### Requirement: Reciprocal rank fusion SHALL accept weights
A profile with `fusion = "rrf"` and `rrf_weights` SHALL send Qdrant a weighted reciprocal rank fusion, one weight per prefetch in prefetch order; without `rrf_weights` the fusion SHALL be unweighted.

#### Scenario: Dense weighted over keywords
- **WHEN** a hybrid profile prefetches `body` and `keywords` with `rrf_weights = [3, 1]`
- **THEN** the Qdrant query fuses the two prefetches with weights 3 and 1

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
- **THEN** items whose `publicationTitle`, `proceedingsTitle`, `bookTitle` or `repository` contains the word match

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

### Requirement: Element prefetches SHALL return grouped chunks
A profile that prefetches an equation, figure or table vector SHALL fuse its prefetches once, group the fused points by `index.chunk_id` in fused order, up to three points per chunk, and return one chunk hit per group, scored by its best point. Chunks missing from their group SHALL be fetched by ID in one request. Such a profile SHALL return no element hits.

#### Scenario: Equation leads to its passage
- **WHEN** an equation point ranks first and the chunk that holds it is not among the fused points
- **THEN** the first hit is that chunk, fetched by ID, with the equation in its `matched`

#### Scenario: Chunk and element agree
- **WHEN** a chunk point and a figure point of the same chunk are both fused
- **THEN** one hit is returned for that chunk, with the figure in its `matched`

### Requirement: Chunk hits SHALL list their matched elements
A chunk hit of a profile with element prefetches SHALL include `matched`: the elements of its group in fused order, each with `kind`, `labels` (omitted when empty), `content`, `description` (when enriched), `page` and, for a figure or table with an image, its image resource URI. Hits without matched elements SHALL omit `matched`.

#### Scenario: Figure match
- **WHEN** figure 5 of attachment `ATT12345` matches a query
- **THEN** the hit of its chunk lists it in `matched` with its caption and `laboro://attachments/ATT12345/images/…`

### Requirement: Model requests SHALL back off when rate-limited
Embedding, rerank and enrichment requests SHALL retry transport errors, HTTP 429 and 5xx up to five times with capped exponential backoff and full jitter, waiting at least the response's `Retry-After`. A `Retry-After` over one minute SHALL fail the request at once. Other statuses SHALL fail at once.

#### Scenario: A burst of searches hits the reranker's limit
- **WHEN** the reranker answers 429 twice and then succeeds
- **THEN** the search returns its hits

#### Scenario: The limit persists
- **WHEN** the reranker answers 429 to all six attempts
- **THEN** the search fails with the rate limit named

### Requirement: A profile SHALL be unavailable only for what it needs
When an embedding endpoint's or reranker's `api_key_env` variable is not set, the profiles that use it SHALL be unavailable with that reason, and the other profiles SHALL run. Searching an unavailable profile SHALL fail with the reason before any request.

#### Scenario: The reranker key is missing
- **WHEN** the variable of the reranker of profile `reranked` is not set
- **THEN** `reranked` fails naming the variable, and a profile without a reranker searches

### Requirement: Hit detail SHALL be selectable
`zotero_semantic_search` SHALL accept `detail`: `concise` (default) leaves out each hit's `references` and the page URIs of its `resources`; `full` returns them. `index search` SHALL be unaffected.

#### Scenario: Default detail
- **WHEN** a search runs without `detail`
- **THEN** no hit carries `references` or page URIs

### Requirement: An unreachable Qdrant SHALL be reported as such
When Qdrant cannot be reached (a refused connection or gRPC `Unavailable`), `zotero_semantic_search` SHALL fail with an error that names Qdrant's URL, says the user has to start it and that the search can be retried then.

#### Scenario: Qdrant is down
- **WHEN** a search runs while nothing listens at Qdrant's URL
- **THEN** the tool error names that URL and says Qdrant is not reachable
