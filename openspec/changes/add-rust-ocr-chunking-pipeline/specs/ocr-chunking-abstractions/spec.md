## ADDED Requirements

### Requirement: The indexing pipeline SHALL define extensible OCR output abstractions
The Rust indexing pipeline SHALL define OCR output abstractions that allow MinerU to be the first OCR backend without making MinerU-specific output shapes the only supported model.

#### Scenario: First OCR backend is MinerU
- **WHEN** the initial implementation integrates MinerU
- **THEN** the pipeline represents MinerU's direct Markdown result as a concrete OCR output type rather than exposing raw API payloads to downstream chunking code

#### Scenario: A later OCR backend is introduced
- **WHEN** a future change adds a different OCR strategy
- **THEN** that backend can produce the same OCR-output abstraction without requiring the chunking or Qdrant payload contracts to be redesigned

### Requirement: OCR transport SHALL be abstracted from OCR output consumption
The Rust indexing pipeline SHALL separate transport concerns from OCR output domain objects so synchronous and asynchronous MinerU requests can yield the same OCR-output abstractions.

#### Scenario: Different transport modes return equivalent OCR output
- **WHEN** the OCR integration obtains equivalent Markdown content through either the synchronous or asynchronous MinerU flow
- **THEN** downstream chunking code receives the same OCR-output abstraction instead of transport-specific payload types

### Requirement: OCR outputs SHALL be chunkable
The Rust indexing pipeline SHALL define a `Chunkable` abstraction that can be implemented by OCR outputs and other future content sources that are suitable for chunking.

#### Scenario: Raw Markdown OCR output is produced
- **WHEN** the phase-1 MinerU integration returns final Markdown
- **THEN** the corresponding OCR output type satisfies the `Chunkable` contract used by chunkers

### Requirement: Chunkable OCR output SHALL expose a typed chunk-location surface
The `Chunkable` contract SHALL expose the chunk-location information needed by the selected `Chunker` so chunk identity can be derived from source-relative locations without hard-coding one location shape into the generic chunk model.

#### Scenario: Phase-1 Markdown chunk is created
- **WHEN** a chunker emits a chunk from normalized Markdown in the initial implementation slice
- **THEN** the chunk can be related back to a location value provided by the originating `Chunkable` implementation

#### Scenario: Later structured OCR output is introduced
- **WHEN** a future OCR strategy adds richer structure such as layout identities or bounding boxes
- **THEN** the chunking model may use richer location values without invalidating the phase-1 abstraction boundary

### Requirement: Chunking SHALL be abstracted behind a Chunker contract
The Rust indexing pipeline SHALL define a `Chunker` abstraction that accepts `Chunkable` input and returns typed chunks for indexing.

#### Scenario: Chunking a document for indexing
- **WHEN** the indexing pipeline prepares content for embedding and Qdrant upsert
- **THEN** it invokes a `Chunker` over `Chunkable` input rather than hard-coding one OCR-specific splitting path

### Requirement: Chunks SHALL carry inherited metadata
The chunk abstraction SHALL preserve chunk text together with the Zotero metadata and provenance inherited from the originating content.

#### Scenario: Chunk is produced from OCR output
- **WHEN** a `Chunker` returns chunk results from an OCR-backed input
- **THEN** each chunk includes the chunk content plus inherited metadata needed for filtering, provenance, and later Rust-side deserialization

### Requirement: The generic chunk model SHALL keep location as an inner typed value
The generic chunk model SHALL include a dedicated inner location value produced by the chunking flow instead of hard-coding normalized start/end fields directly into the generic chunk contract.

#### Scenario: Phase-1 markdown chunk location is recorded
- **WHEN** a phase-1 chunk is produced from normalized Markdown
- **THEN** the chunk stores the Markdown byte/span-based location in its inner location value rather than flattening it into generic top-level location fields

#### Scenario: Chunk carries Zotero item identity
- **WHEN** a chunk is produced for indexing
- **THEN** parent item and attachment identity are supplied through the inherited Zotero metadata attached to the chunk rather than duplicated as separate generic chunk fields

### Requirement: Phase-1 chunk identity SHALL be based on the phase-1 chunk-location value
The phase-1 chunk identity model SHALL incorporate the phase-1 chunk-location value derived from normalized Markdown.

#### Scenario: Reindex unchanged normalized Markdown
- **WHEN** the same normalized Markdown content is chunked again with the same chunker version and OCR-processing identity
- **THEN** the resulting chunk identities remain stable because they are derived from deterministic phase-1 chunk-location values
