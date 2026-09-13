## ADDED Requirements

### Requirement: The indexing pipeline SHALL materialize provider output for semantic ingestion
The system SHALL provide a Rust indexing pipeline that resolves Zotero attachment targets, obtains provider artifacts, constructs provider-native documents, materializes provider-owned chunk payloads and deterministic point-identity inputs, and produces an orchestrator-owned vector synchronization plan. Embedding, Qdrant compatibility validation, and Qdrant mutations belong to `add-qdrant-semantic-ingestion-retrieval`.

#### Scenario: Successful materialization plan
- **WHEN** the Rust indexing pipeline resolves a valid PDF attachment and selected provider profile
- **THEN** it produces deterministic point-identity inputs, complete payload parts, vector-input selections, and prior memberships for the Qdrant ingestion capability without performing embeddings or Qdrant mutations itself

### Requirement: The indexing pipeline SHALL invoke a local MinerU CLI through uvx
The system SHALL invoke exact package coordinate `mineru[all]==3.4.5` through `uvx --from 'mineru[all]==3.4.5' mineru` for each local extraction. The canonical coordinate string SHALL participate unchanged in extraction-processing identity and cache-key derivation. It SHALL provide one input document and an application-owned temporary output directory, wait for the CLI process to complete, and SHALL NOT run, supervise, poll, or expose a MinerU HTTP service in V1.

#### Scenario: MinerU CLI extraction succeeds
- **WHEN** the Rust indexing pipeline requests rich MinerU extraction for a valid attachment
- **THEN** it invokes the configured pinned MinerU CLI through `uvx`, waits for successful completion, and obtains the result only from files written beneath its temporary output directory

#### Scenario: MinerU CLI cannot complete
- **WHEN** the `uvx` command cannot start or the MinerU CLI exits unsuccessfully
- **THEN** the indexing job receives a structured extraction failure containing the exit status and bounded diagnostic output

### Requirement: The first extraction integration slice SHALL bootstrap the MinerU ContentProvider
The first MinerU-backed indexing slice SHALL generate concrete Rust parsing types with Typify from version-controlled JSON Schemas for supported `content_list_v2` structures. The `content_list_v2` input SHALL be composed from a base schema and schemas derived per observed top-level element type so that the generated parser preserves variant-specific content shapes. The slice SHALL retain the complete MinerU CLI output tree as the provider artifact bundle, derive MinerUDocument from that bundle, and use MinerU-native chunker implementations within `semantic::extraction::mineru` for structure-aware chunking.

#### Scenario: Initial MinerU extraction request
- **WHEN** the Rust indexing pipeline requests MinerU output in the initial implementation slice
- **THEN** it retains every regular file emitted below the private output directory under stable relative names, validates the required supported structured artifact, and derives MinerUDocument locally from the retained bundle

#### Scenario: Generated MinerU types are compiled
- **WHEN** the build processes the supported MinerU JSON Schemas
- **THEN** it composes the supported `content_list_v2` schema into type-discriminated variants before Typify emits Rust types into `OUT_DIR`, the MinerU submodule includes them privately, and the build reruns when a consumed schema artifact changes

### Requirement: MinerU extractor configuration SHALL carry supported extraction flags
The mineru extractor SHALL hold an ordered list of literal MinerU CLI argument tokens as extractor configuration (extractor-owned, with a default and overridable at initialization). The system SHALL forward supported tokens without shell interpretation and SHALL own the source-input and output-directory arguments. It SHALL reject configured arguments that override those application-owned paths or redirect the CLI to a pre-existing MinerU API service.

#### Scenario: Configuration selects MinerU processing options
- **WHEN** the mineru extractor is configured with supported MinerU backend, method, language, or feature flags
- **THEN** the CLI invocation receives those argument tokens unchanged in their requested order in addition to the application-owned input and output arguments

#### Scenario: Caller attempts to redirect or escape the managed workspace
- **WHEN** a caller supplies a source-path, output-path, or existing-API argument
- **THEN** extraction is rejected before a child process is started

### Requirement: MinerU CLI process lifecycle SHALL support cancellation and optional deadlines
The mineru extractor SHALL allow an optional execution timeout as extractor configuration that defaults to no deadline. The system SHALL wait without an application-imposed deadline when none is configured. On explicit cancellation or configured timeout, it SHALL terminate and reap the launched CLI child and report a distinct structured failure.

#### Scenario: No timeout is configured
- **WHEN** the mineru extractor is configured without an execution timeout
- **THEN** the application waits for the MinerU CLI to complete rather than imposing a default deadline

#### Scenario: A deadline or cancellation interrupts extraction
- **WHEN** the mineru extractor reaches its configured deadline or the extraction is cancelled
- **THEN** the application terminates and reaps the child process before returning the corresponding failure

### Requirement: MinerU CLI outputs SHALL have a deterministic success contract
For a successful supported MinerU CLI profile, the system SHALL require canonical Markdown and a supported `content_list_v2` artifact in the private output tree. It SHALL reject missing or ambiguous required outputs. Other regular files in the tree SHALL be retained as provider artifacts without requiring a fixed allowlist.

#### Scenario: Required structured output is available
- **WHEN** MinerU exits successfully and emits one valid supported Markdown artifact and one valid supported `content_list_v2` artifact
- **THEN** the extraction result contains the complete output bundle and is eligible for provider-document derivation

#### Scenario: The output profile is incompatible
- **WHEN** MinerU exits successfully but required Markdown or structured output is missing or ambiguous
- **THEN** extraction fails structurally rather than guessing an output file

### Requirement: The indexing pipeline SHALL cache MinerU extraction artifacts locally
The indexing pipeline SHALL persist cacheable MinerU provider artifact bundles on local disk so repeated processing does not require rerunning equivalent CLI extraction.

#### Scenario: Completed extraction result includes CLI artifacts
- **WHEN** the extraction pipeline receives a completed MinerU CLI output bundle
- **THEN** it persists that complete artifact bundle in the local OCR cache for later reuse

#### Scenario: Cached OCR artifact remains valid
- **WHEN** a later indexing attempt resolves to the same OCR cache identity
- **THEN** the pipeline may reuse the local cached artifact instead of calling MinerU again

### Requirement: Specialized chunks SHALL materialize provider-owned payload and point-identity inputs
The system SHALL materialize every specialized provider chunk into a flat provider-owned `chunk` JSON object, deterministic `PointIdentityInputs`, and provider-advertised Qdrant field-index declarations. The OCR/chunking change SHALL NOT retain a cross-provider shared rust object as a durable Qdrant payload contract.

#### Scenario: MinerU chunk is materialized
- **WHEN** the MinerU chunker emits one specialized chunk
- **THEN** materialization returns one flat `chunk` object and point-identity inputs without embedding, Qdrant client, or MCP result types

### Requirement: Materialization SHALL be idempotent for the same provider representation
The system SHALL support stable deterministic point identity so repeated materialization of unchanged provider representation and chunker configuration does not create duplicate logical points.

#### Scenario: Reindex unchanged content
- **WHEN** the Rust indexing pipeline reprocesses a document whose relevant source content and metadata have not changed
- **THEN** it produces the same point UUID inputs and desired point membership

### Requirement: Indexing integration validation SHALL be supported after each indexing phase
The implementation SHALL support integration validation of the OCR/index-planning concern so cache reuse, SQLite state, selector handling, deterministic `VectorSyncPlan` construction, and test-double `ConfirmedVectorSync` validation can be verified without a live Qdrant service. Live embedding and Qdrant synchronization are acceptance concerns of `add-qdrant-semantic-ingestion-retrieval`.

#### Scenario: Run selector-driven indexing integration tests
- **WHEN** the phase-1 indexing implementation is complete
- **THEN** the project can run integration tests or CLI-driven verification for `index extract`, collection-scoped `index add`, and ledger-scoped `index sync` against controlled fixtures and local state
