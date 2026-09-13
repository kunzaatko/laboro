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
- **WHEN** a caller supplies a valid Qdrant keyword match for `zotero.parent_item.tags.tag`
- **THEN** the converted filter is passed to Qdrant with the configured retrieval query

### Requirement: Semantic search SHALL remain separate from Zotero-native search
Semantic search SHALL query Qdrant and SHALL NOT route through Zotero-native search. The response SHALL contain `summary`, `context`, `results`, and an optional omitted-when-empty `warnings` list. `context` SHALL contain only the active configured library identity; a backend `source`, selected retrieval profile, collection name, and embedding/vector configuration are unnecessary for the model and SHALL NOT be returned. Each ordered result SHALL contain `point_id`, numeric `score`, and the complete stored JSON-object `payload`; vectors SHALL be omitted. Semantic search is one query operation and SHALL NOT expose a per-item partial-failures collection in V1.

#### Scenario: Qdrant returns a match
- **WHEN** the configured retrieval query returns a point
- **THEN** the MCP result preserves its Qdrant point ID, score, and complete payload without exposing raw client types or the selected retrieval profile

#### Scenario: Qdrant returns no matches
- **WHEN** a valid semantic query produces no candidates
- **THEN** the response contains a successful summary, active-library context, an empty `results` array, and no `partial_failures` field

### Requirement: Semantic search warnings SHALL be brief and machine-readable
Each non-fatal warning SHALL contain only a stable `code` and brief `message`. The warnings field SHALL be omitted when empty. Warnings SHALL NOT carry raw dependency objects, credentials, stack traces, or per-point partial-failure payloads.

#### Scenario: Non-fatal retrieval warning is present
- **WHEN** semantic retrieval succeeds but has a bounded non-fatal condition worth presenting
- **THEN** the response includes a brief `{ code, message }` warning while preserving the successful ordered results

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
The request SHALL contain non-empty `query`, optional configured `profile`, optional generated Qdrant `filter`, and optional bounded `limit`. Domain failures SHALL use a concrete `{ category, message, retryable }` contract that delivery maps to MCP tool errors: `InvalidRequest`, `UnknownRetrievalProfile`, `InvalidFilter`, `EmbeddingFailure`, `QdrantUnavailable`, `CollectionIncompatible`, and `QueryFailed`. Messages SHALL be safe and bounded. Authentication secrets, backend source fields, stack traces, and raw dependency types SHALL NOT appear in errors. V1 SHALL fail the whole query rather than return partial results when any required embedding or Qdrant branch fails.

Delivery SHALL distinguish protocol failures from routed tool-execution failures. Malformed JSON-RPC, unroutable requests, and framework-level input deserialization failures SHALL use rmcp/MCP `ErrorData`. After `zotero_semantic_search` is successfully routed, domain validation, embedding, Qdrant, compatibility, and query failures SHALL return `CallToolResult` with `isError = true`, no `structuredContent`, and one concise text content block containing compact JSON `{ category, message, retryable }`. This error JSON is not part of the advertised successful output schema. Exact rmcp 2.x wire forms SHALL have snapshots.

Successful non-fatal conditions such as additive-vector guidance or payload-index rebuilding SHALL remain successful and MAY appear only as brief `{ code, message }` entries in the response's optional warnings field. A fatal incompatible collection SHALL use the tool-error path rather than a warning.

Failure classification SHALL be stable:

| Failure | Category | Retryable |
|---|---|---|
| empty query, invalid limit, invalid request shape after routing | `InvalidRequest` | false |
| unknown configured retrieval profile | `UnknownRetrievalProfile` | false |
| malformed caller filter, or Qdrant rejection with explicitly supported structured detail proving caller field/operator/value error | `InvalidFilter` | false |
| internal generated-filter conversion defect | `QueryFailed` | false |
| unsupported FastEmbed model or model initialization incompatibility | `EmbeddingFailure` | false |
| remote embedding authentication, invalid model/input, or exhausted quota | `EmbeddingFailure` | false |
| remote embedding timeout, connection failure, rate limit, or HTTP 5xx | `EmbeddingFailure` | true |
| Qdrant authentication/authorization failure | `QdrantUnavailable` | false |
| Qdrant timeout, connection failure, `Unavailable`, or supported structured temporary-rate-limit detail | `QdrantUnavailable` | true |
| locally/preflight-established missing collection, missing required vector, or incompatible vector kind/dimension/distance | `CollectionIncompatible` | false |
| malformed/unexpected Qdrant response or non-transient query invariant failure | `QueryFailed` | false |
| other explicitly classified transient Qdrant query failure | `QueryFailed` | true |

An exhausted-quota response SHALL be distinguished from a temporary rate-limit response using provider error details where available. Unknown errors SHALL default to non-retryable `QueryFailed` rather than promising unsafe retries.

For ambiguous Qdrant failures, classification precedence SHALL be:

1. Local REST-filter JSON conversion failure: `InvalidFilter`, non-retryable.
2. Locally established missing collection/vector or incompatible schema from explicit collection preflight: `CollectionIncompatible`, non-retryable.
3. Qdrant `Unauthenticated` or `PermissionDenied`: `QdrantUnavailable`, non-retryable.
4. Qdrant `DeadlineExceeded` or `Unavailable`: `QdrantUnavailable`, retryable.
5. Qdrant `ResourceExhausted` with an explicitly supported structured temporary-rate-limit detail: `QdrantUnavailable`, retryable.
6. Ambiguous server `InvalidArgument`, `NotFound`, or `ResourceExhausted` without supported structured proof: `QueryFailed`, non-retryable.
7. Malformed successful response or client-side response conversion/invariant failure: `QueryFailed`, non-retryable.
8. Any unrecognized status/detail: `QueryFailed`, non-retryable.

The first matching specific rule SHALL win. Error-message text SHALL NOT classify a failure. More specific public categories SHALL be used only when local validation or an explicitly supported structured detail proves them.

#### Scenario: Caller selects an unknown profile
- **WHEN** the request names a retrieval profile absent from static configuration
- **THEN** the tool returns `UnknownRetrievalProfile` without contacting an embedding backend or Qdrant

#### Scenario: One RRF embedding branch fails
- **WHEN** one required query-embedding branch fails before Qdrant retrieval
- **THEN** the complete query fails with `EmbeddingFailure` and no partial result set

#### Scenario: Qdrant is unavailable
- **WHEN** the configured external Qdrant endpoint cannot complete the query
- **THEN** the tool returns `QdrantUnavailable` with bounded contextual detail and no credentials

#### Scenario: Routed request contains an invalid native filter
- **WHEN** the handler receives a syntactically routed request whose filter cannot convert to the pinned Qdrant filter type
- **THEN** it returns an error `CallToolResult` whose text is compact `InvalidFilter` JSON and whose `structuredContent` is absent

#### Scenario: Request cannot deserialize against the tool schema
- **WHEN** rmcp cannot deserialize the tool input before handler execution
- **THEN** the framework returns a protocol invalid-parameters error rather than a successful or domain-error result envelope

#### Scenario: Remote embedding provider rate-limits a query
- **WHEN** a required query embedding returns a temporary rate-limit response after bounded attempts
- **THEN** the tool returns `EmbeddingFailure` with `retryable = true`

#### Scenario: Configured collection lacks the required named vector
- **WHEN** retrieval validation observes that the collection cannot execute its profile
- **THEN** the tool returns non-retryable `CollectionIncompatible`

#### Scenario: Qdrant rejects an unknown filter field
- **WHEN** a filter passes local conversion but Qdrant returns ambiguous `InvalidArgument` without a supported typed detail
- **THEN** the tool returns non-retryable `QueryFailed` rather than classifying from message text

#### Scenario: Qdrant authentication fails
- **WHEN** Qdrant returns `Unauthenticated` or `PermissionDenied`
- **THEN** the tool returns non-retryable `QdrantUnavailable`
