## ADDED Requirements

### Requirement: The indexing pipeline SHALL ingest documents into the shared semantic collection from Rust
The system SHALL provide a Rust indexing pipeline that receives indexing inputs, produces chunks and embeddings, and upserts them into the shared Qdrant collection contract.

#### Scenario: Successful indexing job
- **WHEN** the Rust indexing pipeline receives a valid document and associated Zotero metadata for indexing
- **THEN** it upserts one or more chunk points into the semantic collection using the shared contract

#### Scenario: Collection contract validation fails
- **WHEN** the Rust indexing pipeline detects that the target collection is incompatible with the expected contract
- **THEN** it fails the indexing job with a structured compatibility error instead of writing inconsistent points

### Requirement: The indexing pipeline SHALL invoke a local MinerU CLI through uvx
The system SHALL invoke a pinned, supported MinerU CLI package through `uvx` for each local extraction. It SHALL provide one input document and an application-owned temporary output directory, wait for the CLI process to complete, and SHALL NOT run, supervise, poll, or expose a MinerU HTTP service in V1.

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
The implementation SHALL support end-to-end integration validation of the indexing concern so cache reuse, SQLite state, selector handling, and Qdrant synchronization can be verified after each major indexing phase.

#### Scenario: Run selector-driven indexing integration tests
- **WHEN** the phase-1 indexing implementation is complete
- **THEN** the project can run integration tests or CLI-driven verification for `index add` and `index sync` selectors against controlled fixtures and local state

#### Scenario: Run Zotero metadata payload-refresh integration tests
- **WHEN** indexed attachment content and materialization identities remain stable while Zotero metadata changes
- **THEN** the project can verify that `index sync` refreshes payloads for existing deterministic point IDs without rerunning extraction, chunking, or embedding
