## ADDED Requirements

### Requirement: The indexing pipeline SHALL ingest documents into the shared semantic collection from Rust
The system SHALL provide a Rust indexing pipeline that receives indexing inputs, produces chunks and embeddings, and upserts them into the shared Qdrant collection contract.

#### Scenario: Successful indexing job
- **WHEN** the Rust indexing pipeline receives a valid document and associated Zotero metadata for indexing
- **THEN** it upserts one or more chunk points into the semantic collection using the shared contract

#### Scenario: Collection contract validation fails
- **WHEN** the Rust indexing pipeline detects that the target collection is incompatible with the expected contract
- **THEN** it fails the indexing job with a structured compatibility error instead of writing inconsistent points

### Requirement: The indexing pipeline SHALL use a manual bounded MinerU HTTP client
The system SHALL implement a small manual Rust HTTP client below `semantic::extraction::mineru` for exactly `POST /file_parse`, `POST /tasks`, `GET /tasks/{task_id}`, and `GET /tasks/{task_id}/result`. It SHALL use the shared HTTP execution facilities but SHALL NOT generate a client from `openapi/miner-u-api.json`.

#### Scenario: MinerU request is constructed
- **WHEN** the Rust indexing pipeline constructs a MinerU API request
- **THEN** it uses the explicit provider-local request and response handling for one of the four supported endpoints

#### Scenario: MinerU response bodies are received
- **WHEN** the manual client receives a successful MinerU response
- **THEN** it validates the provider response and routes typed document-artifact parsing to the MinerU submodule instead of relying on the incomplete OpenAPI success schema

### Requirement: The first extraction integration slice SHALL bootstrap the MinerU ContentProvider
The first MinerU-backed indexing slice SHALL generate concrete Rust parsing types with Typify from version-controlled JSON Schemas for supported `content_list_v2` and `middle.json` structures. The `content_list_v2` input SHALL be composed from a base schema and schemas derived per observed top-level element type so that the generated parser preserves variant-specific content shapes. The slice SHALL retain the provider artifact bundle, construct MinerUDocument, and use MinerU-native chunker implementations within `semantic::extraction::mineru` for structure-aware chunking.

#### Scenario: Initial MinerU extraction request
- **WHEN** the Rust indexing pipeline requests MinerU output in the initial implementation slice
- **THEN** it obtains structured artifacts required to construct MinerUDocument, validates the supported schema/version, and retains the canonical ZIP bundle when supplied

#### Scenario: Generated MinerU types are compiled
- **WHEN** the build processes the supported MinerU JSON Schemas
- **THEN** it composes the supported `content_list_v2` schema into type-discriminated variants before Typify emits Rust types into `OUT_DIR`, the MinerU submodule includes them privately, and the build reruns when a consumed schema artifact changes

### Requirement: The extraction integration SHALL support both synchronous and asynchronous MinerU transport modes
The indexing pipeline SHALL define extraction transport behavior that can use both synchronous and asynchronous MinerU flows.

#### Scenario: Short document uses direct parse
- **WHEN** the indexing pipeline performs a phase-1 OCR request suitable for the synchronous MinerU endpoint
- **THEN** it can obtain structured extraction artifacts through the synchronous flow without routing through the task API

#### Scenario: Long-running or artifact-oriented OCR request uses task flow
- **WHEN** the indexing pipeline needs to use a long-running or ZIP-oriented OCR request
- **THEN** it can submit, poll, and retrieve structured results through asynchronous task endpoints without changing downstream MinerUDocument or chunk materialization contracts

### Requirement: The application SHALL support a managed `uvx` MinerU runtime
The application SHALL support a default local MinerU runtime mode in which a Tokio supervisor starts a pinned `uvx` command as a child process, waits for a defined readiness probe, captures diagnostic output, and terminates and reaps the process at indexing-session shutdown. The system SHALL retain an external HTTP mode as an operational alternative.

#### Scenario: Managed MinerU startup succeeds
- **WHEN** an indexing session uses managed MinerU mode
- **THEN** the supervisor starts a loopback-bound pinned `uvx` command, verifies readiness before dispatching requests, and exposes the resulting endpoint only to the integration adapter

#### Scenario: Managed MinerU stops unexpectedly
- **WHEN** the managed child exits unexpectedly
- **THEN** the supervisor reports a structured failure and may apply the configured bounded restart policy without exposing process-specific details to domain chunking code

#### Scenario: Indexing session ends
- **WHEN** the indexing session is cancelled or completes
- **THEN** the supervisor performs bounded shutdown, kills if necessary, and waits for child termination so no orphan process remains

### Requirement: The indexing pipeline SHALL cache MinerU extraction artifacts locally
The indexing pipeline SHALL persist cacheable MinerU provider artifact bundles on local disk so repeated processing does not require re-requesting equivalent extraction output.

#### Scenario: Completed extraction result includes ZIP artifacts
- **WHEN** the extraction pipeline receives a completed MinerU result that includes a ZIP artifact bundle
- **THEN** it persists that artifact bundle in the local OCR cache for later reuse

#### Scenario: Cached OCR artifact remains valid
- **WHEN** a later indexing attempt resolves to the same OCR cache identity
- **THEN** the pipeline may reuse the local cached artifact instead of calling MinerU again

### Requirement: Indexed chunks SHALL carry canonical and provider-specific metadata
The system SHALL materialize every specialized chunk into IndexChunk with full Zotero-native metadata, explicit provenance, canonical location, and validated namespaced chunk metadata that may be filtered in Qdrant.

#### Scenario: Retrieve an indexed chunk later
- **WHEN** a semantic query returns a previously indexed chunk
- **THEN** the stored payload includes chunk provenance, canonical location, namespaced chunk metadata, and full Zotero metadata required for later Rust-side deserialization, filtering, and on-demand rendering

### Requirement: Indexing SHALL be idempotent for the same source content
The system SHALL support stable chunk identity so repeated indexing of unchanged content does not create duplicate logical records.

#### Scenario: Reindex unchanged content
- **WHEN** the Rust indexing pipeline reprocesses a document whose relevant source content and metadata have not changed
- **THEN** it updates or reuses the same logical chunk identities rather than creating duplicate records for the same content

### Requirement: Indexing integration validation SHALL be supported after each indexing phase
The implementation SHALL support end-to-end integration validation of the indexing concern so cache reuse, SQLite state, selector handling, metadata-only resync, and Qdrant synchronization can be verified after each major indexing phase.

#### Scenario: Run selector-driven indexing integration tests
- **WHEN** the phase-1 indexing implementation is complete
- **THEN** the project can run integration tests or CLI-driven verification for `index add` and `index sync` selectors against controlled fixtures and local state

#### Scenario: Run metadata-only resync integration tests
- **WHEN** the metadata-resync behavior is implemented
- **THEN** the project can verify that payloads are refreshed for existing deterministic point IDs without rerunning OCR for unchanged source content
