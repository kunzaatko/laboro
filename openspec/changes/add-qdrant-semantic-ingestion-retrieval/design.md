## Context

Qdrant points consist naturally of an ID, JSON payload, and one or more named vectors. ZoteroMCP has two independent payload sources: Zotero parent/attachment metadata and provider/chunker chunk output. A single canonical Rust payload struct would couple these evolving sources and constrain collection-specific vector composition. The revised design keeps payload fragments untyped at the composition boundary while keeping configuration and Qdrant index/vector declarations concrete and validated.

## Goals / Non-Goals

**Goals:**
- Make collection configuration the source of truth for payload-to-vector bindings and retrieval profiles.
- Preserve source-native Zotero field names and a flat provider/chunker-owned chunk object.
- Support local dense and sparse FastEmbed profiles, remote dense profiles, and RRF retrieval.
- Use provider-declared Qdrant payload indexes without a global application payload schema.
- Keep deterministic point identity independent from payload values and embedding inputs.

**Non-Goals:**
- Define a generic vector-store abstraction.
- Validate raw query filters against payload schemas in V1.
- Support arbitrary application-defined model artifacts, multivectors, reranking, or arbitrary rendering/templates.
- Treat Qdrant payload indexes as complete write schemas.

## Decisions

### Decision: Compose one multiform JSON payload from disjoint providers

The Qdrant payload is an owned JSON object with exactly three reserved roots:

```text
zotero.parent_item
zotero.attachment
chunk
```

The Zotero payload provider preserves Zotero API field spelling under the two Zotero objects, including fields such as `creators`, `title`, `itemType`, `abstractNote`, `tags`, `links`, and attachment metadata. The selected extraction-provider/chunker pipeline emits a flat `chunk` object containing `content`, `ordinal`, and provider-owned chunk facts. Every provider schema SHALL assign one canonical field name and one stable JSON type/cardinality to each concept. MinerU aggregation fields use plural array-valued keys such as `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types`; a single value is represented as a one-element array, never by an alternative singular key. A MinerU chunk may aggregate multiple source nodes across multiple pages.

There is no global Rust type capable of representing the full payload and no payload-level schema registry. The composition boundary requires every fragment to be an object and reserves each root to its owner. Overlapping payload paths are configuration errors.

### Decision: Qdrant point ID is the only durable chunk linkage ID

No `chunk.id` field is stored in payload. The Qdrant point ID is a deterministic UUIDv5 derived from configured Zotero library identity, stable parent and attachment keys, Zotero-metadata `AttachmentFreshnessIdentity`, extraction/provider-document identity, chunker identity/configuration, and the chunker's deterministic ordinal. The fixed namespace is UUIDv5 of `urn:zotero-mcp:qdrant-point` in the standard URL namespace; canonical inputs use fixed-order length-prefixed UTF-8 fields and a big-endian `u64` ordinal. Collection name scopes ledger synchronization but does not enter point identity. Payload values—including content, location fields, and other Zotero metadata—do not participate in point identity.

The ordinal is the minimal discriminator between outputs of one deterministic provider/chunker run. A changed provider/extraction/chunker identity creates a new point set; payload changes alone do not.

### Decision: Payload-part providers advertise Qdrant index fragments

A focused `PayloadPartProvider` behavior seam emits Qdrant-specific declarations directly from the pinned Rust client:

```text
PayloadPart {
  root,
  fragment: JSON object,
  indexes: [(absolute field path, qdrant-client field-index schema)]
}
```

Zotero and each built-in provider/chunker implementation own a payload version, fragment, and declarations. They SHALL use the pinned `qdrant-client` field-index types rather than an application mirror enum, but SHALL NOT construct clients, inspect collections, or perform mutations. Identical declarations deduplicate. The orchestrator obtains the combined declaration set and asks Qdrant integration to reconcile it before ingestion. Missing indexes are created with `wait=true`; compatible indexes are reused; changed same-path schemas are deleted and recreated with `wait=true`. A provider payload-version bump marks affected payloads stale and triggers complete replacement plus input-digest-based selective re-embedding; no global payload fingerprint is introduced.

`PayloadPartProvider` is an intentionally small object-safe composition seam for the built-in Zotero and provider/chunker payload owners and their test doubles. It is not a plugin registry or trait hierarchy; dispatch selects complete provider pipelines, and Qdrant access remains exclusively in the Qdrant integration.

Payload indexes are operational Qdrant filter indexes, not a complete payload schema or application validation system.

There is no global V1 index-selection configuration. Initial Zotero declarations cover parent/attachment keys, parent `itemType`, parent `tags.tag`, readable `collections.name`/`collections.path`, `creators.lastName`, and attachment `contentType`/`linkMode` as keyword fields. Initial MinerU declarations cover `chunk.pages` as integer plus `chunk.node_types` and `chunk.content_types` as keyword fields. Providers preserve all other payload fields without proactively indexing them and may intentionally expand declarations only with a payload-version bump.

An absent configured collection is created from all currently configured dense and sparse vector definitions before payload-index reconciliation. A later missing named vector is added with `wait=true` without blocking current synchronization; prior collection-scoped targets are marked stale for that vector and delivery advises `index sync`. Existing vectors with incompatible kind, dimension, or distance fail before point mutation. Removed configured vectors remain untouched. The application introduces no global collection/payload fingerprint: provider-owned payload versions are the explicit signal for payload contract evolution.

### Decision: Arbitrarily named collection vectors bind one payload string path to one embedding profile

The map key below `collections.<collection>.vectors` is an arbitrary user-selected Qdrant vector name such as `content`, `abstract`, or `keywords`; names such as `dense` and `sparse` are examples, not reserved names and do not create vectors implicitly. V1 uses a deliberately narrow input selector: each configured named vector specifies exactly one dot-delimited path whose payload value must be a string, a `required` boolean that defaults to `true`, and one embedding profile whose namespace determines whether the vector is dense or sparse. Wildcards, expressions, labels, templates, multiple-field concatenation, and implicit coercion are excluded. A missing or non-string required value fails vector materialization for that point; an optional value omits only that named vector while preserving the point payload and other vectors.

The selected field value is profile-specific embedding input. It does not alter point identity or the stored payload.

Collection map keys are stable logical configuration identities used by CLI `--into` and collection-scoped ledger records. Exactly one configured collection is the default. `index add` and `index sync` resolve omitted `--into` to that default; explicit `--into` selects another configured collection without changing the default. The physical Qdrant collection name is resolved from the logical configuration entry and is not accepted as an undeclared ad hoc CLI value.

### Decision: Dense and sparse profiles use separate configuration namespaces

```toml
[embedding.dense.my_dense]
backend = "fastembed"
model = "BAAI/bge-m3"

[embedding.sparse.my_sparse]
model = "BAAI/bge-m3"

[collections.my_docs.vectors.content_dense]
input = "chunk.content"
embedding = "my_dense"

[collections.my_docs.vectors.content_sparse]
input = "chunk.content"
embedding = "my_sparse"
```

Dense profile model strings resolve through FastEmbed's dense catalog or a configured remote dense backend. Sparse profile model strings resolve through FastEmbed's sparse catalog. ZoteroMCP maintains no duplicate model allowlist. The corresponding dependency owns model download/cache/runtime lifecycle and returns unsupported-model errors.

Effective local dense dimension is derived from initialized FastEmbed model metadata. Remote dense profiles declare their effective dimension. Each dense collection vector owns its Qdrant distance and defaults to cosine when omitted. Sparse outputs retain index/value pairs and use a named sparse-vector configuration without dense dimension or distance values. V1 passes selected document and query strings directly to the embedding dependency; model-specific query/document preprocessing remains a later TODO rather than a configurable prefix, rendering, or prompt-template language.

V1 pins `fastembed = 6.0.2` with text-only Hugging Face/Rustls and downloaded-ORT-binary features, `async-openai = 0.41.3` with Rustls embedding/middleware features, and `tiktoken-rs = 0.12.0`. FastEmbed model initialization and inference are synchronous and SHALL run behind a bounded blocking adapter such as `spawn_blocking`, never directly on a Tokio worker. FastEmbed continues to own catalog-model download, cache, tokenizer, ONNX session, and platform compatibility.

Remote dense profiles reference one named backend and declare logical model and effective dimension separately from routing. OpenAI-compatible backends configure base URL and API-key environment-variable name. Azure backends configure endpoint, deployment, API version, and API-key environment-variable name. Defaults are a 60-second request timeout, concurrency four, three total attempts, at most 128 inputs, 8,000 estimated tokens per input, and 250,000 estimated tokens per request. The adapter retries connection failures, HTTP 429, and HTTP 5xx with exponential backoff and `Retry-After`; authentication, invalid-model/input, and exhausted-quota failures are terminal. It restores output order by response index and completes all embeddings before Qdrant mutation.

### Decision: Retrieval profiles select configured vectors and RRF fusion

A retrieval profile references one collection and one or more configured collection vectors. A one-vector profile issues a native nearest-neighbor query. A multi-vector dense/sparse profile issues native Qdrant prefetch queries and fuses them with RRF. Static configuration selects exactly one default profile, defines a global `max_request_limit = 50`, and gives each profile `default_limit = 10`. Multi-vector profiles additionally define `prefetch_limit = 20` and explicit `rrf_k = 2`. A request may override only its final limit within `1..=max_request_limit`; each effective branch limit is `max(configured prefetch_limit, requested final limit)`. Multivectors, weighted fusion, DBSF, reranking, score thresholds, offsets, and per-branch filters are excluded.

Points that omit a named vector because its configured payload input is optional and absent do not participate in that vector's nearest-neighbor prefetch. Other vectors on the point remain eligible, and RRF combines only the results returned by each configured prefetch.

The optional request filter is one top-level Qdrant filter applied to every branch. Qdrant performs candidate deduplication and RRF fusion. An empty branch contributes no candidates; all-empty branches produce a successful empty result. Required query-embedding or Qdrant branch failure fails the complete request. Results preserve Qdrant order, and V1 does not promise a stable order among exactly tied scores.

MCP callers may select a configured retrieval-profile name, but never an embedding profile, arbitrary vector name, payload input path, model, or fusion expression. Exactly one retrieval profile is the configured default.

### Decision: Generate the filter contract from a pinned Qdrant REST schema

`zotero_semantic_search` accepts an optional JSON object using Qdrant's documented REST filter grammar. V1 SHALL pin the Qdrant server to `1.19.0`, `qdrant-client` to `1.20.0`, Typify to `0.7.0`, and Schemars to `1.2.2`. The justfile SHALL define `QDRANT_VERSION := "1.19.0"`, immutable upstream commit `74f3e85b9473c62560006c043e13737ce6b48412`, versioned source path `docs/redoc/v1.19.x/openapi.json`, and SHA-256 `fdeae0035a6fc2afe6b881be9ec01ed0da08f670592aff823039331772782342`. One public `fetch-qdrant-openapi` recipe SHALL orchestrate private fetch, checksum validation, OpenAPI validation, recursive Filter-component extraction, and Typify-generation recipes. The extraction recipe SHALL be an inline Python recipe body using `set script-interpreter := ["uv", "run", "--script"]`; it SHALL NOT require a separate repository Python script. It SHALL copy the recursive `Filter` component graph into standalone JSON Schema 2020-12 at `schemas/qdrant/filter.json`, normalize OpenAPI 3.0 nullability, and preserve recursive references. Pinned Typify generation SHALL create checked-in local Serde/Schemars request types at `src/semantic/qdrant/generated/filter.rs`, included directly by the semantic Qdrant module without `build.rs`. The generated REST types SHALL convert explicitly and exhaustively to protobuf-generated `qdrant_client::qdrant::Filter` execution types for every variant represented by the pinned schema. Conversion validates grammar and values but not field paths against provider index declarations. Normal builds SHALL use checked-in extracted schema and generated Rust without network or code generation. The complete downloaded OpenAPI SHALL remain temporary.

If a specific upstream Filter variant is proven impossible to normalize or convert through `qdrant-client` 1.20.0, a version-pinned local compatibility schema MAY omit only that proven-incompatible variant. Every omission SHALL cite the upstream schema path and incompatibility, have rejection/fixture coverage, appear in the generated MCP schema snapshot, and leave all other upstream variants unchanged. The fallback SHALL NOT introduce application-specific filter syntax or silently broaden or narrow unrelated grammar.

Typify SHALL add `schemars::JsonSchema` to the generated filter graph. The MCP request wrapper SHALL provide tool-specific descriptions. If upstream nested descriptions are unsuitable for an LLM, the implementation MAY make only a simple deterministic description-only Schemars transform to `schema_for!(SemanticSearchRequest)` before registering the tool. The transform SHALL NOT flatten the recursive model, replace generated request types, or change validation semantics, and SHALL have snapshot coverage. Broader MCP-schema restructuring is outside this change and will be addressed separately if client testing demonstrates a need. Generated Rust SHALL NOT be edited manually.

### Decision: Keep Qdrant client/server and complete-payload replacement semantics

V1 connects to a configured Qdrant server through `qdrant-client`. Whenever payload-provider input changes, the orchestrator rebuilds all payload parts and replaces the complete desired payload so removed source fields cannot remain stale. For each configured named vector, it compares the previous and desired selected string plus embedding-profile identity: unselected-field changes preserve the vector, while selected-string or profile changes re-embed only that vector. `update_vectors` preserves unaffected named vectors. Lifecycle mutations that permit ledger advancement use `wait=true`.

The orchestrator remains the sole SQLx ledger operator. It supplies immutable vector-sync plans and commits state only after confirmed Qdrant results. Qdrant integration never reads or writes the ledger.

Collection setup is an explicit idempotent preflight, not an implicit point mutation. After persisting the desired job, orchestration supplies `CollectionReconcilePlan`; Qdrant returns `ConfirmedCollectionReconciliation` with added-vector and changed-index facts. Orchestration records resulting staleness, then computes all required embeddings before the first point mutation and executes the existing `VectorSyncPlan`/`ConfirmedVectorSync` lifecycle. A reconciliation failure prevents embedding and point mutation and leaves the persisted job retryable or terminal according to the error category.

The ledger records, per library/target/qdrant-collection point membership and named vector, its embedding-profile identity, selected payload path, embedding-input digest, provider payload versions, and synchronized generation. Steady-state target and membership rows do not retain a duplicate full chunk payload. Complete payload reconstruction rehydrates the retained provider artifact bundle and deterministically rebuilds the provider document and chunks before combining them with current Zotero payload parts. A pending/retryable immutable sync job temporarily stores complete payload and selected-input snapshots for exact crash replay and may prune them after terminal application.

V1 uses a deliberately simple convergence protocol rather than distributed transactions: persist one immutable desired sync job, reconcile collection schema and persist resulting staleness, compute all required embeddings before point mutation, execute deterministic idempotent Qdrant operations with `wait=true`, and commit the ledger generation only after every required operation succeeds. A partial, transient, or uncertain dispatch outcome changes `dispatching` to `retryable` for complete replay; `pending` means persisted but never claimed. No outcome triggers rollback or a second synchronization framework.

### Decision: Qdrant is an externally managed service in V1

The application consumes `qdrant.grpc_url`, optional `qdrant.api_key_env`, and `qdrant.request_timeout_seconds` defaulting to 30; it does not start, stop, supervise, download, or containerize Qdrant. TLS behavior follows the configured endpoint and client support. Developer convenience recipes SHALL use Podman to start and stop the official pinned `qdrant/qdrant:v1.19.0` image, publish REST port 6333 and gRPC port 6334 on loopback, retain data in the named volume `zotero-mcp-qdrant-data`, and use `/readyz` on the REST port for readiness. The stop recipe SHALL remove the disposable container but SHALL NOT delete the named volume. Production lifecycle, authentication, TLS, backup, and remote deployment remain operator responsibilities.

### Decision: Publish schema and profile context later through MCP resources

Provider index declarations, collection vectors, and retrieval profiles are concrete configuration data suitable for a later MCP resource. That resource is not implemented in this change, but current names/descriptions must remain serializable without exposing credentials.

## Risks / Trade-offs

- Removing payload-schema validation maximizes flexibility but moves malformed-field behavior to Qdrant and providers.
- Raw filter JSON couples the public tool to Qdrant's REST grammar and pinned server compatibility.
- Ordinal-based identity assumes provider/chunker output ordering is deterministic.
- A single string selector keeps V1 simple but cannot compose title, abstract, and content into one vector.
- Online readiness tracking and backfill orchestration for newly added vector definitions are outside this change.
- Sparse and dense model catalogs differ even when a model family name is shared.

## Migration Plan

1. Replace the existing canonical `IndexChunk` persistence boundary with provider-owned chunk output plus deterministic point-ID inputs.
2. Define payload-part provider behavior and assemble the three reserved payload roots.
3. Define collection, dense/sparse embedding, vector, and retrieval configuration contracts.
4. Reconcile vector and payload-index configuration with Qdrant before ingestion.
5. Implement vector materialization, point synchronization, and durable ledger handoff.
6. Implement one-vector and RRF retrieval plus raw-filter conversion.
7. Add `zotero_semantic_search`; add provider/profile MCP resources in a later change.
