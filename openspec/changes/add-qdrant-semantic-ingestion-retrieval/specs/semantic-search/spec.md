## ADDED Requirements

### Requirement: Semantic search SHALL use configured retrieval profiles
`zotero_semantic_search` SHALL query Qdrant through a configured retrieval profile. A request MAY select a configured profile name; when omitted, the configured default retrieval profile SHALL be used. Callers SHALL NOT provide arbitrary embedding profiles, vector names, models, payload input paths, or fusion expressions.

#### Scenario: Caller omits retrieval profile
- **WHEN** a semantic query does not name a retrieval profile
- **THEN** the configured default profile determines query embeddings, vectors, and retrieval behavior

### Requirement: Retrieval profiles SHALL support one-vector and RRF retrieval
A one-vector profile SHALL execute native nearest-neighbor retrieval against its configured dense or sparse vector. A profile with multiple configured dense/sparse vectors SHALL execute native Qdrant prefetches and RRF fusion. Static configuration SHALL select exactly one default profile and SHALL define `max_request_limit = 50`. Every profile SHALL default `default_limit` to 10. Multi-vector profiles SHALL default `prefetch_limit` to 20 and `rrf_k` to 2. V1 SHALL NOT support multivectors, weighted fusion, DBSF, reranking, score thresholds, offsets, or per-branch filters.

Points lacking an optional named vector SHALL not participate in that vector's prefetch. Their other vectors SHALL remain eligible, and RRF SHALL fuse only the result lists returned by each configured prefetch.

#### Scenario: Hybrid retrieval profile is selected
- **WHEN** a configured profile references dense and sparse vectors
- **THEN** semantic retrieval embeds the query through their profiles, executes both prefetches, and applies native Qdrant RRF

#### Scenario: A point lacks one optional vector
- **WHEN** an RRF profile queries several named vectors and a point lacks one optional vector
- **THEN** that point may still be returned through another vector's prefetch and participates in fusion only through result lists that contain it

#### Scenario: Caller overrides the final limit
- **WHEN** a valid request limit is greater than a multi-vector profile's configured prefetch limit
- **THEN** every branch uses an effective prefetch limit equal to the requested final limit so candidate depth is never below the final limit

#### Scenario: One prefetch branch returns no candidates
- **WHEN** a valid RRF query has one empty branch and another non-empty branch
- **THEN** Qdrant fuses the returned branch results without treating the empty branch as an error

#### Scenario: All prefetch branches return no candidates
- **WHEN** every valid branch returns an empty candidate list
- **THEN** semantic search succeeds with an empty ordered result list

### Requirement: Semantic search SHALL accept raw Qdrant filter JSON
The MCP request MAY include one top-level JSON object using the supported Qdrant REST filter grammar. The same filter SHALL apply to every prefetch branch. The local request types and MCP schema SHALL be generated with pinned Typify from a checked-in standalone Filter JSON Schema derived from the official Qdrant server `1.19.0` OpenAPI component graph. Generated filter types SHALL derive `schemars::JsonSchema`. The hand-written MCP request wrapper SHALL add tool-specific descriptions; a deterministic description-only transformation of `schema_for!(SemanticSearchRequest)` MAY improve upstream nested descriptions without altering validation semantics. The generated REST representation SHALL convert explicitly and exhaustively to the pinned `qdrant-client` `Filter` execution type for every variant represented by the pinned schema and SHALL NOT validate field paths or operators against payload-provider index declarations in V1. Malformed or unsupported grammar SHALL fail before querying Qdrant.

#### Scenario: Caller filters Zotero tags
- **WHEN** a caller supplies a valid Qdrant keyword match for `zotero.parent_item.tags`
- **THEN** the converted filter is passed to Qdrant with the configured retrieval query

### Requirement: Semantic search SHALL remain separate from Zotero-native search
Semantic search SHALL query Qdrant and SHALL NOT route through Zotero-native search. The semantic result SHALL use the established MCP result-envelope shape with a short summary, active library and Qdrant source context, ordered results, and an optional brief warnings list. Each result SHALL include point ID, score, and complete stored payload; vectors SHALL be omitted. The selected retrieval-profile name and internal embedding/vector configuration SHALL NOT be exposed in the result. Semantic search is one query operation and SHALL NOT expose a per-item partial-failures collection in V1.

#### Scenario: Qdrant returns a match
- **WHEN** the configured retrieval query returns a point
- **THEN** the MCP result preserves its Qdrant point ID, score, and complete payload without exposing raw client types or the selected retrieval profile

### Requirement: Semantic retrieval SHALL use the MCP tool result-count default
The request MAY provide a final result limit in `1..=max_request_limit`. When omitted, `zotero_semantic_search` SHALL use the selected profile's `default_limit`, which defaults to 10. For a multi-vector profile, each effective prefetch limit SHALL be `max(profile.prefetch_limit, final_limit)`.

#### Scenario: Caller omits result limit
- **WHEN** a caller submits semantic search without a limit
- **THEN** the MCP tool applies the selected profile's default result count

#### Scenario: Caller exceeds the configured maximum
- **WHEN** a caller requests a limit greater than `max_request_limit`
- **THEN** the tool returns `InvalidRequest` before embedding or Qdrant work

### Requirement: Semantic retrieval SHALL preserve Qdrant ranking semantics
The application SHALL preserve Qdrant's returned result order and SHALL treat duplicate point IDs across prefetches as one fused result produced by Qdrant. V1 SHALL NOT promise deterministic secondary ordering for exactly tied scores and SHALL NOT apply a client-side score threshold or re-sort non-tied results.

#### Scenario: Two results have the same fused score
- **WHEN** Qdrant returns two points with exactly equal scores
- **THEN** the application preserves their returned order without claiming that repeated queries must preserve the tie order

### Requirement: Semantic search SHALL expose stable request and error contracts
The request SHALL contain non-empty `query`, optional configured `profile`, optional generated Qdrant `filter`, and optional bounded `limit`. Domain failures SHALL use stable categories that delivery maps to MCP tool errors while preserving safe source context: `InvalidRequest`, `UnknownRetrievalProfile`, `InvalidFilter`, `EmbeddingFailure`, `QdrantUnavailable`, `CollectionIncompatible`, and `QueryFailed`. Authentication secrets and raw dependency types SHALL NOT appear in errors. V1 SHALL fail the whole query rather than return partial results when any required embedding or Qdrant branch fails.

#### Scenario: Caller selects an unknown profile
- **WHEN** the request names a retrieval profile absent from static configuration
- **THEN** the tool returns `UnknownRetrievalProfile` without contacting an embedding backend or Qdrant

#### Scenario: One RRF embedding branch fails
- **WHEN** one required query-embedding branch fails before Qdrant retrieval
- **THEN** the complete query fails with `EmbeddingFailure` and no partial result set

#### Scenario: Qdrant is unavailable
- **WHEN** the configured external Qdrant endpoint cannot complete the query
- **THEN** the tool returns `QdrantUnavailable` with bounded contextual detail and no credentials
