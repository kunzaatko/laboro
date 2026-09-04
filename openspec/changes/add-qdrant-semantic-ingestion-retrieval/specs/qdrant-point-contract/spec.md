## ADDED Requirements

### Requirement: Qdrant points SHALL use deterministic point identity and multiform payloads
Each indexed chunk SHALL produce one Qdrant point whose deterministic UUID is the only durable chunk linkage identifier. A concrete `PointIdentityInputs` contract SHALL contain stable Zotero parent and attachment keys, attachment-content identity, provider/extraction and provider-document identity, chunker identity/configuration, and deterministic chunk ordinal. The UUID SHALL derive only from that contract. Payload values, chunk content, content digests, and location enrichment SHALL NOT affect point identity; any legacy content/location-derived chunk ID SHALL NOT be used as the Qdrant point ID.

#### Scenario: One document produces multiple chunks
- **WHEN** one deterministic provider/chunker run emits chunks with different ordinals
- **THEN** each chunk receives a distinct deterministic Qdrant point UUID

#### Scenario: One provider run repeats an ordinal
- **WHEN** one deterministic provider/chunker run emits more than one chunk with the same ordinal
- **THEN** materialization fails before Qdrant mutation rather than silently colliding on a point UUID

### Requirement: V1 Payload providers SHALL compose three reserved JSON roots
The complete Qdrant payload SHALL be an untyped JSON object composed from `zotero.parent_item`, `zotero.attachment`, and `chunk`. Zotero payload fields SHALL preserve Zotero source casing. The provider/chunker-owned `chunk` object SHALL be flat and may include `content`, `ordinal`, and other provider facts. Every provider schema SHALL assign one canonical field name and stable JSON type/cardinality to each fact. MinerU SHALL use array-valued `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types`; zero values omit the optional field and one value uses a one-element array. `bounding_boxes` SHALL preserve extracted-document values as a list of objects shaped as `{ "page": <page>, "bbox": <bbox> }` without declaring a Qdrant payload-index schema for the composite value. `semantic_paths` SHALL be a list of path lists. Singular alternatives such as `page` alongside `pages` SHALL NOT be emitted. MinerU chunks SHALL support spanning multiple source nodes and pages. The payload SHALL NOT store a duplicate chunk ID.

#### Scenario: MinerU chunk payload is assembled
- **WHEN** Zotero and MinerU payload providers produce fragments for an attachment chunk
- **THEN** the final payload contains both Zotero objects and one flat chunk object without a global typed payload envelope

#### Scenario: MinerU chunk spans one page
- **WHEN** an aggregated MinerU chunk contains nodes from one page
- **THEN** `chunk.pages` is a one-element array and no alternative `chunk.page` key is emitted

### Requirement: Payload-part providers SHALL advertise payload indexes
Each payload-part provider SHALL emit an owned JSON object and zero or more absolute Qdrant field-index declarations using the pinned `qdrant-client` field-index types directly rather than an application mirror enum. Identical declarations SHALL deduplicate. The same path declared with incompatible Qdrant schema types SHALL fail before collection mutation.

#### Scenario: Zotero tags are declared as keyword values
- **WHEN** the Zotero payload provider advertises `zotero.parent_item.tags` as `keyword`
- **THEN** collection reconciliation creates or validates a keyword payload index for that field path

### Requirement: Collection setup SHALL reconcile provider-declared indexes
Before ingesting points, the orchestrator SHALL collect payload-index declarations and ask the Qdrant integration to compare them with collection `payload_schema`. Compatible indexes SHALL be reused, missing indexes SHALL be created with `wait=true`, and incompatible existing indexes SHALL produce a structured compatibility failure.

#### Scenario: Required index is absent
- **WHEN** collection information lacks a provider-declared field index
- **THEN** Qdrant integration creates it and confirms completion before point ingestion

### Requirement: V1 collection configuration changes SHALL fail safely without automatic vector migration
Compatible existing named vectors and payload indexes SHALL be reused, and missing compatible payload indexes MAY be created. An existing named vector with incompatible kind, dimension, or distance SHALL fail compatibility validation. Adding a configured named vector to a non-empty collection SHALL require an explicit reindex rather than beginning a partial online backfill. Removing a vector from static configuration SHALL leave its existing Qdrant data untouched until an explicit maintenance operation is defined.

#### Scenario: New vector is configured for a populated collection
- **WHEN** static configuration adds a named vector that is absent from a non-empty collection
- **THEN** collection validation fails with explicit reindex guidance and does not create a partially populated vector

### Requirement: Arbitrarily named collection vectors SHALL bind one payload string path to one embedding profile
Every configured named vector SHALL have an arbitrary user-selected Qdrant vector name and reference exactly one dense or sparse embedding profile, one dot-delimited payload path, and a `required` boolean that defaults to `true`. Names such as `dense` and `sparse` SHALL NOT be reserved or implicitly created. The profile namespace determines vector kind. The selected value SHALL be a string. V1 SHALL NOT support wildcard paths, expressions, templates, labels, implicit coercion, multiple-field concatenation, or configurable query/document preprocessing.

#### Scenario: Configured input is not a string
- **WHEN** a point's required vector input path resolves to a missing or non-string payload value
- **THEN** vector materialization fails for that point without sending an embedding request

#### Scenario: Optional configured input is absent
- **WHEN** a point's vector input is configured with `required = false` and resolves to a missing value
- **THEN** the point retains its payload and other vectors while that named vector is omitted

#### Scenario: Previously present optional input disappears
- **WHEN** an optional selected payload value existed in the synchronized generation but is absent from the desired payload
- **THEN** synchronization replaces the complete payload, removes that named vector and its ledger membership, and preserves all other vectors

### Requirement: Dense and sparse embedding profiles SHALL remain distinct
Local dense and sparse profiles SHALL live in separate configuration namespaces and resolve model strings through the corresponding FastEmbed catalog/API. Dense vectors SHALL declare dimension and distance in Qdrant; sparse vectors SHALL use named sparse configuration and index/value pairs. The application SHALL NOT maintain a duplicate model allowlist.

#### Scenario: Configured FastEmbed model is unsupported for the profile kind
- **WHEN** a dense or sparse profile model string cannot resolve through the corresponding FastEmbed catalog
- **THEN** configuration or initialization fails with the dependency error and profile context

### Requirement: Dense vector shape SHALL be resolved before collection compatibility
Local dense vector dimensions SHALL come from initialized FastEmbed model metadata. Remote dense profiles SHALL configure their effective dimensions. Each dense collection vector MAY configure its Qdrant distance and SHALL default to cosine when omitted. Sparse vectors SHALL NOT declare dense dimension or distance values.

#### Scenario: Local dense collection vector is provisioned
- **WHEN** collection compatibility requires the local vector dimension
- **THEN** the configured FastEmbed model is initialized and its reported dimension is used to create or validate the named Qdrant vector

### Requirement: Complete payload replacement SHALL drive profile-specific vector invalidation
When source payload input changes, the orchestrator SHALL rebuild all payload parts and replace the complete desired payload for retained points. It SHALL compare each configured named vector's selected previous and desired string plus embedding-profile identity. Unselected-field changes SHALL preserve that vector; selected-string or embedding-profile changes SHALL re-embed that vector.

The rebuilt provider chunk payload SHALL be obtained by rehydrating the retained provider artifact bundle and deterministically reconstructing the provider document and chunk outputs. The ledger SHALL NOT be required to retain a duplicate complete chunk payload.

#### Scenario: Parent abstract changes and only the abstract vector selects it
- **WHEN** `zotero.parent_item.abstractNote` changes while chunk content remains stable
- **THEN** ingestion replaces the complete payload and re-embeds only configured vectors selecting that abstract path

### Requirement: Point synchronization SHALL replace complete payloads and preserve unaffected vectors
Payload-provider input changes SHALL rebuild and replace the complete intended payload so removed fields cannot remain stale. Vector synchronization SHALL update or remove only named vectors invalidated by changed selected input or embedding-profile identity and SHALL preserve unaffected named vectors. Ledger-advancing mutations SHALL use `wait=true`.

#### Scenario: A sparse vector is added to an existing point
- **WHEN** an existing point receives a newly materialized sparse profile vector
- **THEN** ingestion updates that named vector without deleting its dense vectors or payload

### Requirement: Vector synchronization SHALL converge through one persisted desired job
The orchestrator SHALL persist one immutable desired sync job and dispatch the corresponding `VectorSyncPlan`. Qdrant ingestion SHALL compute every required embedding before its first Qdrant mutation, then execute deterministic idempotent operations with `wait=true` in this order: create/upsert new desired points with complete payload and desired vectors; replace complete payloads on retained points and update changed/new vectors; remove stale named vectors; delete points with no remaining desired vector memberships. It SHALL return `ConfirmedVectorSync` containing matching job ID, target, generation, plan digest, and resulting point/vector memberships only after every required operation succeeds. Partial or uncertain outcomes SHALL leave the orchestrator-owned job pending for complete replay and SHALL NOT require rollback or a distributed transaction.

#### Scenario: Qdrant fails after applying only part of a sync job
- **WHEN** a deterministic sync operation returns an error or uncertain outcome before every operation is confirmed
- **THEN** the orchestrator leaves the desired job pending and a retry reapplies the complete desired plan without advancing the successful ledger generation prematurely

#### Scenario: A point loses its last desired vector membership
- **WHEN** stale-vector removal leaves a prior point with no desired vector membership for any configured vector
- **THEN** Qdrant ingestion deletes that point only after desired point/vector upserts and updates have been confirmed

#### Scenario: Plan confirmation does not match the active generation
- **WHEN** the returned confirmation has a different job ID, target, generation, or plan digest
- **THEN** the orchestrator rejects it and does not advance ledger state

### Requirement: Qdrant SHALL be externally managed in V1
The application SHALL connect using `qdrant.grpc_url`, MAY load credentials from the environment variable named by `qdrant.api_key_env`, and SHALL apply `qdrant.request_timeout_seconds`. It SHALL NOT manage the Qdrant process or container lifecycle. Repository development recipes SHALL provide local start, readiness, and stop operations using the official pinned Qdrant 1.19.0 Docker image, loopback REST/gRPC ports, and the named volume `zotero-mcp-qdrant-data`. Stop SHALL remove the disposable container without deleting that volume.

#### Scenario: Application starts without reachable Qdrant
- **WHEN** the configured external Qdrant endpoint is unavailable
- **THEN** semantic ingestion and retrieval return contextual connection/readiness failures without attempting to start a server
