## ADDED Requirements

### Requirement: Qdrant points SHALL use deterministic point identity and multiform payloads
Each indexed chunk SHALL produce one Qdrant point whose deterministic UUID is the only durable chunk linkage identifier. Provider/chunker output and `PointIdentityInputs` SHALL use a deterministic `usize` ordinal. A concrete `PointIdentityInputs` contract SHALL contain configured Zotero library type and ID, stable parent and attachment keys, deterministic Zotero-metadata `AttachmentFreshnessIdentity`, provider ID, extraction-processing identity, provider-document identity, chunker identity, chunker-configuration digest, and ordinal in that fixed order. Every textual value SHALL use its validated canonical UTF-8 representation, prefixed by an unsigned 32-bit big-endian byte length. For platform-independent UUID derivation, the `usize` ordinal SHALL be checked into `u64` and serialized as unsigned 64-bit big-endian bytes; conversion failure SHALL be an identity error and SHALL NOT saturate. The application namespace SHALL be `UUIDv5(UUID_NAMESPACE_URL, "urn:zotero-mcp:qdrant-point")`; the point UUID SHALL be UUIDv5 of the canonical input bytes in that namespace. Qdrant collection name SHALL scope ledger synchronization but SHALL NOT enter point UUID derivation. Payload values, chunk content, content digests, and location enrichment SHALL NOT affect point identity; any legacy content/location-derived chunk ID SHALL NOT be used as the Qdrant point ID.

#### Scenario: One document produces multiple chunks
- **WHEN** one deterministic provider/chunker run emits chunks with different ordinals
- **THEN** each chunk receives a distinct deterministic Qdrant point UUID

#### Scenario: One provider run repeats an ordinal
- **WHEN** one deterministic provider/chunker run emits more than one chunk with the same ordinal
- **THEN** materialization fails before Qdrant mutation rather than silently colliding on a point UUID

#### Scenario: A provider chunk batch is materialized
- **WHEN** one provider/chunker run completes
- **THEN** batch validation checks every `usize` ordinal for deterministic uniqueness and checked `u64` serialization before ledger or Qdrant work; ordinals need not be contiguous

#### Scenario: Identical Zotero keys occur in different libraries
- **WHEN** two configured libraries expose the same parent and attachment keys
- **THEN** their different library identities produce distinct Qdrant point UUIDs

#### Scenario: Point identity implementation is verified
- **WHEN** the implementation serializes checked-in golden `PointIdentityInputs`
- **THEN** it produces the exact checked-in expected UUID values without an additional identity-contract version field

### Requirement: V1 Payload providers SHALL compose three reserved JSON roots
The complete Qdrant payload SHALL be an untyped JSON object composed from `zotero.parent_item`, `zotero.attachment`, and `chunk`. Zotero payload fields SHALL preserve Zotero source casing. The provider/chunker-owned `chunk` object SHALL be flat and may include `content`, `ordinal`, and other provider facts. Every provider schema SHALL assign one canonical field name and stable JSON type/cardinality to each fact. MinerU SHALL use array-valued `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types`; zero values omit the optional field and one value uses a one-element array. `bounding_boxes` SHALL preserve extracted-document values as a list of objects shaped as `{ "page": <page>, "bbox": <bbox> }` without declaring a Qdrant payload-index schema for the composite value. `semantic_paths` SHALL be a list of path lists. Singular alternatives such as `page` alongside `pages` SHALL NOT be emitted. MinerU chunks SHALL support spanning multiple source nodes and pages. The payload SHALL NOT store a duplicate chunk ID.

#### Scenario: MinerU chunk payload is assembled
- **WHEN** Zotero and MinerU payload providers produce fragments for an attachment chunk
- **THEN** the final payload contains both Zotero objects and one flat chunk object without a global typed payload envelope

#### Scenario: MinerU chunk spans one page
- **WHEN** an aggregated MinerU chunk contains nodes from one page
- **THEN** `chunk.pages` is a one-element array and no alternative `chunk.page` key is emitted

### Requirement: Zotero payload parts SHALL be curated and agent-readable
The Qdrant payload SHALL use the exact versioned V1 `zotero.parent_item` and `zotero.attachment` field/type/cardinality/omission contract defined by the prerequisite `zotero-indexing-source-contract`; it SHALL NOT independently broaden, flatten, rename, or reinterpret those fields. Operational freshness fields remain outside the model-facing payload.

Each parent `collections` entry SHALL contain human-readable `name` and full hierarchical `path`. Internal collection keys SHALL remain resolver/ledger values and SHALL NOT be required in the model-facing payload. The payload SHALL contain the complete current Zotero membership rather than only collections that selected the item.

#### Scenario: Same collection leaf name occurs in two paths
- **WHEN** an item belongs to two Zotero collections with the same leaf name
- **THEN** their different full `path` values preserve agent-readable disambiguation

### Requirement: Chunk payload SHALL omit operational provider identities
The model-facing `chunk` object SHALL NOT contain provider, extraction-processing, provider-document, parser-schema, chunker-configuration, cache, artifact, or plan identity fields. Those values remain in `PointIdentityInputs` and orchestrator-owned ledger provenance. Agent-useful structural facts such as pages, bounding boxes, semantic paths, node types, and content types remain allowed.

#### Scenario: Retrieved point is inspected by a model
- **WHEN** semantic search returns the complete stored payload
- **THEN** `chunk` contains content and useful source-structure facts without operational provider/cache/plan identity fields

### Requirement: Payload-part providers SHALL advertise payload indexes
Each payload-part provider SHALL emit a provider-owned payload version, an owned JSON object, and zero or more absolute Qdrant field-index declarations using the pinned `qdrant-client` field-index types directly. Providers MAY declare index fragments but SHALL NOT instantiate Qdrant clients, inspect/reconcile collections, or perform Qdrant mutations. Identical declarations SHALL deduplicate; two desired declarations assigning incompatible schemas to the same path SHALL fail configuration before collection mutation. This desired-declaration conflict is distinct from reconciling one valid changed declaration against an older Qdrant index.

V1 has no global user-configurable payload-index toggle. The Zotero payload provider SHALL initially declare keyword indexes for parent/attachment keys, parent `itemType`, `tags.tag`, `collections.name`, `collections.path`, `creators.lastName`, attachment `contentType`, and attachment `linkMode`. The MinerU chunk payload provider SHALL initially declare an integer index for `chunk.pages` and keyword indexes for `chunk.node_types` and `chunk.content_types`. Other preserved fields remain filterable through native Qdrant behavior but are not proactively indexed until their owning provider deliberately adds a versioned declaration.

#### Scenario: Zotero tags are declared as keyword values
- **WHEN** the Zotero payload provider advertises `zotero.parent_item.tags.tag` as `keyword`
- **THEN** collection reconciliation creates or validates a keyword payload index for that field path

#### Scenario: Provider preserves a field without declaring an index
- **WHEN** a payload contains a provider-owned field outside the initial declaration set
- **THEN** ingestion preserves the field without creating a proactive Qdrant payload index for it

### Requirement: Collection setup SHALL reconcile provider-declared indexes
Before ingesting points, the orchestrator SHALL collect provider payload versions and payload-index declarations and ask the Qdrant integration to compare them with collection `payload_schema`. Compatible indexes SHALL be reused and missing indexes SHALL be created with `wait=true`. When the same path has a changed schema type, Qdrant integration SHALL delete the old payload index and create the declared replacement with `wait=true`; payload values remain intact while Qdrant rebuilds the operational index. A provider payload-version change SHALL mark affected point payloads stale for deterministic replacement without a global application payload fingerprint.

`wait=true` SHALL mean that the individual schema or point mutation is applied and confirmed by Qdrant. It SHALL NOT be described as completing background optimizer/index-rebuild work or making the multi-operation sync plan atomic. Replacing an index on a populated collection SHALL emit a brief maintenance warning because query performance may be affected while Qdrant rebuilds structures.

#### Scenario: Required index is absent
- **WHEN** collection information lacks a provider-declared field index
- **THEN** Qdrant integration creates it and confirms completion before point ingestion

#### Scenario: Provider changes an indexed field schema
- **WHEN** a bumped provider payload version declares a different Qdrant field-index type for an existing path
- **THEN** Qdrant integration replaces that operational payload index, confirms the individual mutations, emits a brief rebuild warning, and orchestration marks provider payloads stale without deleting stored payload fields

### Requirement: Missing configured collections SHALL be created from static configuration
When a configured Qdrant collection is absent, Qdrant integration SHALL create it with all currently configured dense and sparse named-vector definitions, confirm creation with `wait=true`, and then reconcile provider-declared payload indexes. Existing collections SHALL be validated before point mutation.

#### Scenario: First ingestion targets an absent collection
- **WHEN** the external Qdrant service is reachable but the configured collection does not exist
- **THEN** Qdrant integration creates the collection and its current named-vector configuration before creating payload indexes or ingesting points

### Requirement: V1 collection configuration changes SHALL reconcile additive vectors without blocking synchronization
Compatible existing named vectors and payload indexes SHALL be reused. An existing named vector with incompatible kind, dimension, or distance SHALL fail compatibility validation. A configured named vector absent from an existing collection SHALL be added with `wait=true`; current ingestion and synchronization SHALL continue, while existing collection-scoped target memberships are marked stale for that vector and delivery emits brief guidance to run `index sync`.

A vector removed from static configuration SHALL become `retired`, not stale. Ordinary `index sync` SHALL preserve its Qdrant vector values and ledger memberships, exclude it from current desired-vector comparison and retrieval-profile validation, and SHALL NOT delete a point whose only remaining memberships are retired. Retired vectors require a later explicit maintenance operation for removal. Re-adding the same compatible vector name SHALL reactivate its membership; changed binding/profile identity SHALL mark it stale for backfill.

Physically present retired named-vector schemas SHALL be permitted extras during collection compatibility checks. They SHALL be excluded from the desired collection-schema digest and SHALL neither be removed nor make the collection incompatible. Re-adding a retired name SHALL require compatible Qdrant kind, dimension, and distance; an unchanged binding may reactivate existing memberships, while changed binding/profile identity marks them stale.

#### Scenario: New vector is configured for a populated collection
- **WHEN** static configuration adds a named vector that is absent from a non-empty collection
- **THEN** Qdrant integration adds the vector, current synchronization continues, existing targets are marked stale for that vector, and delivery warns that `index sync` will backfill stale chunks

#### Scenario: Configured vector is removed
- **WHEN** a previously managed named vector is absent from current static configuration
- **THEN** orchestration marks its memberships retired, ordinary sync preserves the Qdrant data, and points carrying only retired vectors are not deleted

#### Scenario: Collection contains a retired vector schema
- **WHEN** collection inspection finds a physically present named vector recorded as retired but absent from desired configuration
- **THEN** compatibility succeeds without including that vector in the desired schema digest or deleting it

### Requirement: Arbitrarily named collection vectors SHALL bind one payload string path to one embedding profile
Every configured named vector SHALL have an arbitrary user-selected Qdrant vector name and reference exactly one dense or sparse embedding profile, one dot-delimited payload path, and a `required` boolean that defaults to `true`. Names such as `dense` and `sparse` SHALL NOT be reserved or implicitly created. The profile namespace determines vector kind. The selected value SHALL be a string. V1 SHALL NOT support wildcard paths, expressions, templates, labels, implicit coercion, multiple-field concatenation, or configurable query/document preprocessing.

V1 dot paths SHALL traverse JSON object members only. Each non-empty segment names one object key literally; arrays, numeric indexes, wildcards, and escaping literal dots are unsupported. Every intermediate value must be an object and the final value must be exactly a JSON string. Missing or null final values follow `required`; object, array, number, and boolean final values are type errors even when the binding is optional.

#### Scenario: Configured input is not a string
- **WHEN** a point's required vector input path resolves to a missing or non-string payload value
- **THEN** vector materialization fails for that point without sending an embedding request

#### Scenario: Configured path reaches an array
- **WHEN** a vector input such as `zotero.parent_item.tags` reaches an array or attempts a numeric array segment
- **THEN** vector materialization fails as an unsupported/non-string input rather than joining or coercing values

#### Scenario: Optional configured input is absent
- **WHEN** a point's vector input is configured with `required = false` and resolves to a missing value
- **THEN** the point retains its payload and other vectors while that named vector is omitted

### Requirement: A materialized chunk with no active vector inputs SHALL NOT create a payload-only point
After resolving every configured vector binding, a newly materialized chunk with zero active vector inputs SHALL be skipped with stable reason `no_vector_input`; Qdrant SHALL NOT receive a payload-only point. For an existing point whose previously active inputs all become absent, synchronization SHALL remove those active vectors, preserve any retired vectors, and delete the point only when no retired membership remains. This is a successful desired-state operation with a brief warning, not a terminal materialization failure.

#### Scenario: New chunk has only absent optional inputs
- **WHEN** every configured vector binding is optional and absent for a new chunk
- **THEN** ingestion creates no Qdrant point and reports `skipped` with reason `no_vector_input`

#### Scenario: Existing point loses all active optional inputs
- **WHEN** every active vector input becomes absent
- **THEN** synchronization removes active vectors, preserves retired vectors, and deletes the point only if no retired membership remains

#### Scenario: Previously present optional input disappears
- **WHEN** an optional selected payload value existed in the synchronized generation but is absent from the desired payload
- **THEN** synchronization replaces the complete payload, removes that named vector and its ledger membership, and preserves all other vectors

### Requirement: Dense and sparse embedding profiles SHALL remain distinct
Local dense and sparse profiles SHALL live in separate configuration namespaces and resolve model strings through the corresponding FastEmbed catalog/API. Dense vectors SHALL declare dimension and distance in Qdrant; sparse vectors SHALL use named sparse configuration and index/value pairs. The application SHALL NOT maintain a duplicate model allowlist.

#### Scenario: Configured FastEmbed model is unsupported for the profile kind
- **WHEN** a dense or sparse profile model string cannot resolve through the corresponding FastEmbed catalog
- **THEN** configuration or initialization fails with the dependency error and profile context

### Requirement: Local embedding execution SHALL isolate FastEmbed blocking work
FastEmbed model initialization and dense/sparse inference SHALL execute through a bounded blocking adapter rather than directly on a Tokio worker. FastEmbed SHALL continue to own catalog resolution, download, cache, tokenizer, ONNX session, and platform errors.

#### Scenario: Async ingestion requests local embeddings
- **WHEN** orchestration invokes a local dense or sparse profile
- **THEN** the embedding adapter performs synchronous FastEmbed work on its blocking boundary and returns concrete vectors without blocking the async runtime worker

### Requirement: Remote dense backends SHALL have explicit OpenAI-compatible configuration and bounded batching
A named OpenAI-compatible backend SHALL configure `base_url`, `api_key_env`, and optional operational overrides. A named Azure OpenAI backend SHALL configure `endpoint`, `deployment`, `api_version`, `api_key_env`, and optional overrides. Dense profiles referencing a remote backend SHALL declare logical model and effective dimension separately from Azure deployment routing. Defaults SHALL be request timeout 60 seconds, concurrency four, three total attempts, maximum 128 inputs per batch, maximum 8,000 estimated tokens per input, and maximum 250,000 estimated tokens per batch.

The adapter SHALL preserve response order by returned index, validate result count/finiteness/dimension, and complete all embedding requests before the first Qdrant mutation. The 60-second timeout applies independently to each attempt. Attempt one is immediate. Retried attempts use full-jitter exponential delay uniformly chosen from zero through `min(2 seconds, 250 milliseconds × 2^(retry_index-1))`. A valid provider `Retry-After` value takes precedence over the calculated delay. Only connection failures, timeout, temporary HTTP 429, and HTTP 5xx are retried within three total attempts. Authentication, invalid model/input, exhausted quota, partial/malformed response, wrong result count, non-finite output, and dimension mismatch SHALL be terminal `EmbeddingFailure`.

Token counting SHALL use the encoding returned by `tiktoken-rs` model lookup for the exact configured model string when supported. Unknown remote models SHALL use `cl100k_base` and mark the estimate approximate. Inputs SHALL retain order and be greedily appended until adding the next would exceed `max_batch_inputs` or `max_batch_tokens`, then begin the next batch. Exact counts SHALL enforce `max_input_tokens` and `max_batch_tokens`. For approximate counts, one estimated over-limit input SHALL become a singleton batch with a warning and SHALL NOT be rejected solely for estimated overflow; `max_batch_tokens` remains a best-effort split target while `max_batch_inputs` remains authoritative.

#### Scenario: Azure deployment name differs from model identity
- **WHEN** an Azure backend routes a dense profile through a configured deployment
- **THEN** deployment controls request routing while the profile's logical model and effective dimension control vector compatibility

#### Scenario: Remote response is indexed out of request order
- **WHEN** an embedding response returns indexed entries in a different order
- **THEN** the adapter restores deterministic input order before building named Qdrant vectors

#### Scenario: Unknown remote model tokenizer is configured
- **WHEN** `tiktoken-rs` cannot resolve the configured model to a known encoding
- **THEN** the adapter uses `cl100k_base`, marks dry-run/runtime estimates approximate, avoids rejecting solely for estimated per-input overflow, and lets the provider enforce its actual model limit

### Requirement: Dense vector shape SHALL be resolved before collection compatibility
Local dense vector dimensions SHALL come from initialized FastEmbed model metadata. During normal add/sync execution, the embedding adapter SHALL initialize each selected local model only as needed to resolve its dimension, then collection reconciliation SHALL complete before embedding inference begins. Initialization failure SHALL be terminal `EmbeddingFailure` and no collection or point mutation for that plan SHALL proceed. Remote dense profiles SHALL configure their effective dimensions. Each dense collection vector MAY configure its Qdrant distance and SHALL default to cosine when omitted. Sparse vectors SHALL NOT declare dense dimension or distance values.

Dry-run SHALL NOT initialize or download FastEmbed models. It MAY report a local dimension only when FastEmbed catalog metadata exposes it without initialization; otherwise dimension and model-dependent execution values SHALL be reported as unknown until execution.

#### Scenario: Local dense collection vector is provisioned
- **WHEN** collection compatibility requires the local vector dimension
- **THEN** the configured FastEmbed model is initialized and its reported dimension is used to create or validate the named Qdrant vector

#### Scenario: Dry-run selects a local model without catalog dimension metadata
- **WHEN** obtaining dimension would require FastEmbed initialization
- **THEN** dry-run reports dimension unknown and performs no model initialization or download

### Requirement: Complete payload replacement SHALL drive profile-specific vector invalidation
When source payload input changes, the orchestrator SHALL rebuild all payload parts and replace the complete desired payload for retained points. It SHALL compare each configured named vector's selected previous and desired string plus embedding-profile identity. Unselected-field changes SHALL preserve that vector; selected-string or embedding-profile changes SHALL re-embed that vector.

The rebuilt provider chunk payload SHALL be obtained by rehydrating the retained provider artifact bundle and deterministically reconstructing the provider document and chunk outputs. Steady-state ledger target/membership rows SHALL NOT retain a duplicate complete chunk payload; pending/retryable immutable jobs SHALL retain complete desired payload/input snapshots for exact replay and MAY prune them after terminal application.

#### Scenario: Parent abstract changes and only the abstract vector selects it
- **WHEN** `zotero.parent_item.abstractNote` changes while chunk content remains stable
- **THEN** ingestion replaces the complete payload and re-embeds only configured vectors selecting that abstract path

### Requirement: Point synchronization SHALL replace complete payloads and preserve unaffected vectors
Payload-provider input changes SHALL rebuild and replace the complete intended payload so removed fields cannot remain stale. Vector synchronization SHALL update or remove only named vectors invalidated by changed selected input or embedding-profile identity and SHALL preserve unaffected named vectors. Ledger-advancing mutations SHALL use `wait=true`.

#### Scenario: A sparse vector is added to an existing point
- **WHEN** an existing point receives a newly materialized sparse profile vector
- **THEN** ingestion updates that named vector without deleting its dense vectors or payload

### Requirement: Collection reconciliation SHALL precede embedding and point mutation through a concrete handoff
After claiming the desired collection-schema generation, the orchestrator SHALL dispatch an idempotent `CollectionReconcilePlan` containing logical and physical collection identity, desired schema generation/digest, dense/sparse named-vector schemas, and provider-declared payload indexes. Qdrant integration SHALL create or validate the collection, add missing vectors, and reconcile payload indexes, then return `ConfirmedCollectionReconciliation` containing matching collection identity, desired generation/digest, observed compatibility, and applied operation facts. Qdrant integration SHALL NOT update SQLx. The orchestrator SHALL derive staleness from persisted desired-versus-applied schema snapshots and transactionally persist that staleness plus the applied schema generation before computing embeddings. Reconciliation failure SHALL prevent embedding and point mutation and leave the job retryable or terminal according to its structured error. Every later `VectorSyncPlan` SHALL carry the applied collection-schema generation/digest and SHALL be rejected before embedding or point mutation when it no longer matches current applied state.

#### Scenario: Collection reconciliation adds a vector
- **WHEN** Qdrant confirms that a configured vector was added
- **THEN** the orchestrator marks prior memberships in that collection stale for the vector before computing the current job's embeddings

#### Scenario: Concurrent callers request one desired schema
- **WHEN** several target jobs require the same active collection-schema generation
- **THEN** Qdrant integration receives at most one claimed reconciliation plan and later point jobs consume the confirmed applied generation

### Requirement: Vector synchronization SHALL converge through one persisted desired job
After confirmed collection reconciliation and persisted staleness, Qdrant ingestion SHALL compute every required embedding before its first point mutation, then execute deterministic idempotent operations with `wait=true` in this order: create/upsert new desired points with complete payload and desired vectors; replace complete payloads on retained points and update changed/new vectors; remove stale active named vectors while preserving retired vectors; delete points with no active or retired vector memberships. Replay SHALL treat an already-present desired point, already-equal payload/vector, already-absent stale vector, already-deleted orphan point, and already-existing compatible collection/index as convergence after re-reading compatibility where needed. It SHALL return `ConfirmedVectorSync` containing matching library, target, collection, job ID, generation, plan digest, and desired resulting point/vector memberships—not merely RPC acknowledgement counts—only after every required operation converges. Partial, transient, or uncertain dispatch outcomes SHALL transition the orchestrator-owned job from `dispatching` to `retryable` for complete replay and SHALL NOT require rollback or a distributed transaction. `pending` is reserved for persisted jobs that have never been claimed.

#### Scenario: Qdrant fails after applying only part of a sync job
- **WHEN** a deterministic sync operation returns an error or uncertain outcome before every operation is confirmed
- **THEN** the orchestrator marks the job retryable and a later claim reapplies the complete desired plan without advancing the successful ledger generation prematurely

#### Scenario: A point loses its last desired vector membership
- **WHEN** stale-vector removal leaves a prior point with no active desired membership and no retired membership
- **THEN** Qdrant ingestion deletes that point only after desired point/vector upserts and updates have been confirmed

#### Scenario: Plan confirmation does not match the active generation
- **WHEN** the returned confirmation has a different job ID, target, generation, or plan digest
- **THEN** the orchestrator rejects it and does not advance ledger state

### Requirement: Qdrant handoffs SHALL consume the authoritative generation guards
Vector ingestion SHALL consume the distinct target_generation and applied schema_generation/schema_digest fields defined by the prerequisite sqlite-index-state-contract handoff. Its confirmation SHALL preserve both bindings; collection-schema generation SHALL NOT stand in for the target-job generation used by orchestrator completion CAS. This SHALL NOT introduce a duplicate Qdrant-owned ledger or handoff contract.

#### Scenario: A target generation changes without schema reconciliation
- **WHEN** later-phase vector execution receives another target job under the same applied schema
- **THEN** it returns that job's target_generation and the unchanged schema binding for the orchestrator's independent validations, without reading or writing SQLx

### Requirement: Qdrant SHALL be externally managed in V1
The application SHALL connect using `qdrant.grpc_url`, MAY load credentials from the environment variable named by `qdrant.api_key_env`, and SHALL apply `qdrant.request_timeout_seconds` with a default of 30 seconds. It SHALL NOT manage the Qdrant process or container lifecycle. Repository development recipes SHALL provide local start, readiness, and stop operations through Podman using the official pinned Qdrant 1.19.0 image, loopback REST/gRPC ports, and the named volume `zotero-mcp-qdrant-data`. Stop SHALL remove the disposable container without deleting that volume.

#### Scenario: Application starts without reachable Qdrant
- **WHEN** the configured external Qdrant endpoint is unavailable
- **THEN** semantic ingestion and retrieval return contextual connection/readiness failures without attempting to start a server
