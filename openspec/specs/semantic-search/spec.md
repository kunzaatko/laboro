# semantic-search Specification

## Purpose

Define semantic search over the indexes: the `zotero_semantic_search` MCP tool and its CLI counterpart, retrieval profiles compiled to Qdrant queries with optional reranking, and hits that describe and link their source.

## Requirements

### Requirement: MCP SHALL expose zotero_semantic_search
The MCP server SHALL expose `zotero_semantic_search`. It SHALL run the requested retrieval profile, with all filters combined by AND, and return hits in the profile's order. The tool SHALL remain distinct from `zotero_search_items`.

#### Scenario: Input
- **WHEN** the tool is called
- **THEN** `query` is required and non-empty, and `limit` is 1–50 with default 10
- **AND** the optional filters are `item_keys`, `item_types`, `tags` (matches any), `collection_key`, `creator` (full-text), `year_from` and `year_to`
- **AND** the optional `profile` is one of the configured profile names, listed in the input schema, and defaults to `[retrieval].default`

#### Scenario: Filtered search
- **WHEN** a caller searches "transformer attention" with `year_from = 2020` and `tags = ["ml"]`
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
Each hit SHALL contain `score` (from the profile's last stage, comparable only within one response), `level`, `item_key`, `title`, `creators`, `year` and `item_type`. Chunk hits SHALL add `attachment_key`, `heading_path`, `pages`, `text`, `references` (omitted when empty) and, over MCP, `section`; document hits SHALL add `abstract` and, over MCP, `attachments`. The other values come from the point payload without Zotero requests.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page
- **THEN** the hit's `references` contains that equation's label, page and LaTeX

#### Scenario: Document hit
- **WHEN** a profile retrieves document points
- **THEN** each hit has `level = "document"`, the item fields and the abstract, and no pages or text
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
