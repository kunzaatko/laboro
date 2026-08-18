## ADDED Requirements

### Requirement: The indexing pipeline SHALL define extensible document-extraction abstractions
The Rust indexing pipeline SHALL define document-extraction abstractions that allow MinerU to be the first provider without making MinerU-specific output shapes the only supported model. An OCR engine is only one capability within a document-extraction provider.

#### Scenario: First document-extraction provider is MinerU
- **WHEN** the initial implementation integrates MinerU
- **THEN** the pipeline retains the provider-native artifact bundle and maps its structured output into a concrete provider-neutral rich document without exposing raw API payloads to downstream chunking code

#### Scenario: A later document-extraction provider is introduced
- **WHEN** a future change adds a provider such as Docling
- **THEN** that provider can produce the same rich-document abstraction without requiring the chunking or Qdrant payload contracts to be redesigned

### Requirement: Extraction transport and runtime SHALL be abstracted from rich-document consumption
The Rust indexing pipeline SHALL separate transport and process-runtime concerns from rich-document domain objects so synchronous and asynchronous MinerU requests, whether served externally or supervised through `uvx`, yield the same extraction-result abstractions.

#### Scenario: Different transport modes return equivalent extraction output
- **WHEN** the extraction integration obtains equivalent structured MinerU output through either synchronous or asynchronous flows
- **THEN** downstream chunking code receives the same rich-document abstraction instead of transport-specific payload types

### Requirement: Rich documents SHALL be the primary chunking input
The Rust indexing pipeline SHALL define a concrete provider-neutral `RichDocument` containing ordered semantic nodes, hierarchy and relations, page anchors, and optional layout provenance. Chunkers SHALL consume `RichDocument`, not a rendered Markdown surface.

#### Scenario: MinerU structured output is produced
- **WHEN** the first MinerU integration receives `content_list_v2` and its associated artifact bundle
- **THEN** it maps ordered content, page indices, bounding boxes, semantic kinds, and available relationships into `RichDocument` before chunking

### Requirement: Rich documents SHALL preserve a typed semantic-location surface
The RichDocument contract SHALL expose the node and location information needed by the selected `Chunker` so chunk identity can be derived from source-relative semantic locations without hard-coding one provider's location shape into the generic chunk model.

#### Scenario: Structure-aware chunk is created
- **WHEN** a chunker emits a chunk from a RichDocument
- **THEN** the chunk can be related back to a deterministic semantic path, ordered node references, page anchors, and available bounding boxes

#### Scenario: A provider supplies additional layout structure
- **WHEN** a future provider supplies richer layout identities, table cells, confidence values, or provider-specific subtypes
- **THEN** the core model preserves portable semantic facets while the lossless artifact bundle retains provider-native information without invalidating the abstraction boundary

### Requirement: Chunking SHALL be abstracted behind a Chunker contract
The Rust indexing pipeline SHALL define a synchronous `Chunker` runtime seam that accepts `RichDocument` input and returns typed chunks for indexing. The chunker SHALL expose a stable identity, version, and configuration fingerprint.

#### Scenario: Chunking a document for indexing
- **WHEN** the indexing pipeline prepares content for embedding and Qdrant upsert
- **THEN** it invokes a `Chunker` over `RichDocument` rather than hard-coding one provider-specific splitting path

### Requirement: Chunks SHALL carry inherited metadata
The chunk abstraction SHALL preserve chunk text together with the Zotero metadata and provenance inherited from the originating content.

#### Scenario: Chunk is produced from OCR output
- **WHEN** a `Chunker` returns chunk results from an OCR-backed input
- **THEN** each chunk includes the chunk content plus inherited metadata needed for filtering, provenance, and later Rust-side deserialization

### Requirement: The generic chunk model SHALL keep semantic location as an inner typed value
The generic chunk model SHALL include a dedicated inner semantic-location value produced by the chunking flow instead of hard-coding rendered-text offsets directly into the generic chunk contract.

#### Scenario: Initial structured chunk location is recorded
- **WHEN** an initial chunk is produced from MinerU-mapped RichDocument content
- **THEN** the chunk stores its semantic path, ordered node references, page anchors, and available bounding boxes in its inner location value rather than flattening provider-specific fields into generic top-level fields

#### Scenario: Chunk carries Zotero item identity
- **WHEN** a chunk is produced for indexing
- **THEN** parent item and attachment identity are supplied through the inherited Zotero metadata attached to the chunk rather than duplicated as separate generic chunk fields

### Requirement: Chunk identity SHALL be based on semantic document and chunker identities
Chunk identity SHALL incorporate the RichDocument identity, the chunker identity and configuration fingerprint, and the deterministic semantic-location value.

#### Scenario: Reindex unchanged rich document
- **WHEN** the same RichDocument is chunked again with the same chunker identity and extraction-processing identity
- **THEN** the resulting chunk identities remain stable because they are derived from deterministic semantic-location values

### Requirement: Provider-native artifacts SHALL be retained losslessly
The pipeline SHALL retain a provider-native artifact bundle separately from RichDocument. The core document model SHALL not embed provider-specific types, and the bundle SHALL retain sufficient native output for debugging, remapping, and advanced provider-specific processing.

#### Scenario: MinerU artifact bundle is retained
- **WHEN** MinerU processing completes
- **THEN** the canonical bundle retains the ZIP and structured artifacts including `middle.json`, `content_list_v2.json`, generated Markdown, and referenced derived files when supplied

### Requirement: Deterministic renderers SHALL derive retrieval views from RichDocument
The pipeline SHALL define a synchronous `DocumentRenderer` runtime seam that derives Markdown, text, HTML, or structured retrieval views from RichDocument. Renderer identity, version, and policy SHALL be part of a rendering-cache identity but SHALL NOT change chunk identity.

#### Scenario: Retrieval needs Markdown
- **WHEN** a retrieval or MCP response needs a Markdown representation
- **THEN** it obtains a deterministic Markdown rendering of the RichDocument rather than treating provider Markdown as the canonical chunking input
