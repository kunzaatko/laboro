## ADDED Requirements

### Requirement: Semantic indexing contracts SHALL live under one root semantic module
The Rust library SHALL place semantic indexing and retrieval contracts beneath a root `semantic` module. Its internal module structure SHALL separate shared chunk, provenance, location, storage-state, Qdrant-retrieval, and orchestration contracts from extraction providers without exposing provider-specific types across unrelated boundaries.

#### Scenario: MinerU extraction is implemented
- **WHEN** the first MinerU implementation is added
- **THEN** its provider-specific document, chunker, provenance, and artifact implementations live below `semantic::extraction::mineru`, while shared materialization, storage, and retrieval code depend only on canonical semantic contracts

### Requirement: Content providers SHALL own concrete document and chunking models
The indexing pipeline SHALL model a document-extraction system as a `ContentProvider`. A provider SHALL yield a concrete provider-document type, a lossless provider artifact bundle, and chunker implementations that accept that provider's document type. An OCR engine is only one possible capability of a ContentProvider.

#### Scenario: MinerU is the first ContentProvider
- **WHEN** MinerU processing completes
- **THEN** the pipeline retains a concrete `MinerUDocument` typed from supported structured artifacts and a lossless bundle containing the ZIP, `middle.json`, `content_list_v2.json`, generated Markdown, and referenced derived files when supplied

#### Scenario: A later ContentProvider is introduced
- **WHEN** a future change adds a provider such as Docling or a text-only parser
- **THEN** it may define its own concrete provider document, chunker, and specialized chunk types without changing the canonical indexing or Qdrant payload contracts

### Requirement: Extraction backends SHALL return lossless provider artifact bundles
The extraction integration boundary SHALL define an ExtractionBackend behavior seam that accepts a source input and returns an extraction identity with a lossless provider artifact bundle. It SHALL NOT require the backend to return a parsed provider document. Provider-local code SHALL derive its concrete document deterministically from the retained bundle before chunking.

#### Scenario: MinerU extraction completes
- **WHEN** the MinerU extraction backend completes successfully
- **THEN** it returns the complete MinerU output bundle and extraction identity, and MinerU-local parsing derives MinerUDocument from that bundle before the MinerU-native chunker runs

#### Scenario: A cached bundle is reused
- **WHEN** an equivalent provider artifact bundle is rehydrated from cache
- **THEN** the provider derives the same supported concrete document without contacting the extraction backend again

### Requirement: V1 SHALL NOT require a provider-neutral Document projection
The V1 semantic model SHALL NOT require a shared provider-neutral Document type or force a ContentProvider to project its native document before chunking. A text-only source SHALL define its own concrete content type and provider-owned chunker. A later change MAY introduce a shared projection only when a concrete provider-neutral consumer requires it.

#### Scenario: Text-only Zotero content is indexed
- **WHEN** the source tier supplies raw Zotero full text without page information
- **THEN** its text-content provider and chunker produce deterministic chunks and flat locations without inventing page or layout values

#### Scenario: Rich provider content is indexed
- **WHEN** MinerU structured output is available
- **THEN** `MineruChunker` consumes `MineruDocument` directly without a required intermediate shared document projection

### Requirement: Canonical locations SHALL support flat and layout-aware content
The canonical location contract SHALL always support deterministic ordered-text grounding and MAY include page anchors, bounding boxes, semantic paths, node references, or other enrichment when a provider can supply them.

#### Scenario: A text-only source creates a chunk
- **WHEN** a text-only provider chunker creates a chunk from content with no page identity
- **THEN** the chunk carries a deterministic ordinal and/or text range and leaves layout-specific fields absent

#### Scenario: A MinerU-native chunker creates a chunk
- **WHEN** a MinerU-native chunker creates a chunk from MinerUDocument
- **THEN** the chunk may carry page, bbox, block, and semantic-location enrichment in addition to deterministic ordered-text grounding

### Requirement: Chunkers SHALL support typed provider-owned inputs and outputs
The internal Chunker runtime seam SHALL use associated `Input` and `Output` types and borrow its input. Each chunker SHALL expose a stable identity, version, and configuration fingerprint. The associated input type SHALL NOT be named `Source`, which is reserved elsewhere for unrelated transport and provenance concepts.

#### Scenario: MinerU-native chunker is configured
- **WHEN** a built-in MinerU layout-aware chunker is selected
- **THEN** its input type is MinerUDocument and its output type may retain MinerU-specific chunk information

### Requirement: Provider profiles SHALL select compatible provider-owned pipelines
The runtime composition boundary SHALL select a finite built-in set of ContentProvider profiles through explicit dispatch. A profile SHALL include supported provider-owned chunking configuration and select a provider-owned document-to-specialized-chunk pipeline as a unit. It SHALL NOT maintain a global compatibility matrix, require a third-party plugin registry, or use a heterogeneous `dyn Chunker` collection.

#### Scenario: A built-in provider is selected
- **WHEN** orchestration selects a MinerU profile with supported chunking configuration
- **THEN** it invokes the corresponding MinerU-owned document-to-specialized-chunk pipeline without resolving a generic chunker from another provider

### Requirement: Shared chunk contracts SHALL be separate from provider-specific implementations
The shared Chunker trait, specialized-chunk materialization contract, IndexChunk, canonical location, and chunk-metadata envelope SHALL live in one common semantic chunk-contract module. A ContentProvider-specific Chunker implementation SHALL live within that provider's extraction submodule and SHALL implement the shared contracts.

#### Scenario: MinerU layout chunker is compiled
- **WHEN** a MinerU-specific layout-aware chunker is added
- **THEN** it is defined under `semantic::extraction::mineru` and implements shared chunk contracts without causing generic semantic storage or retrieval modules to import MinerU types

### Requirement: Specialized chunks SHALL materialize as canonical IndexChunk records
Every chunker output SHALL convert through a validated boundary into one concrete owned `IndexChunk` contract before SQLite state, embedding, or Qdrant code consumes it. IndexChunk SHALL own deterministic chunk identity, embedding text, canonical location, Zotero metadata, source-tier and extraction provenance, and validated chunk metadata.

#### Scenario: MinerU-specific chunk is indexed
- **WHEN** a MinerU-native chunker emits a specialized chunk
- **THEN** the materialization boundary validates and converts it to IndexChunk without requiring retrieval or storage code to interpret MinerU types

### Requirement: Provider-specific provenance SHALL use typed local composition and a concrete durable union
Provider-local specialized chunks SHALL use `ChunkProvenance<T>` where `T` implements the common `ProviderProvenance` behavior and serialization contract. Before SQLite state, Qdrant payload construction, or retrieval consumes a chunk, materialization SHALL convert that provider-local value to the one concrete, explicitly tagged persisted provider-provenance union. The canonical provenance contract SHALL remain fully serializable and deserializable without trait-object registries.

#### Scenario: MinerU chunk provenance is materialized
- **WHEN** a MinerU-native chunk is materialized
- **THEN** its typed MinerU provenance supplies common provenance behavior during materialization and is represented by the tagged MinerU variant in the persisted IndexChunk

#### Scenario: A later built-in provider is introduced
- **WHEN** a future provider is added to the application
- **THEN** it defines its provider-local provenance type and an explicit variant in the persisted union before its chunks can be stored or retrieved

### Requirement: Chunk metadata SHALL be a versioned namespaced indexable map
IndexChunk SHALL contain a typed chunk-metadata envelope with a schema identifier and a namespaced JSON-object map. ContentProvider- and chunker-specific metadata SHALL be eligible for Qdrant payload filtering by default, subject to collection payload-index creation and configured validation limits.

#### Scenario: MinerU chunk metadata is materialized
- **WHEN** a MinerU-native chunk includes content kinds, page span, table, equation, code, footnote, or block-reference information
- **THEN** the materialized IndexChunk stores those values under the MinerU chunk-metadata schema namespace for preservation and metadata filtering

#### Scenario: Metadata conflicts with canonical fields
- **WHEN** specialized chunk metadata attempts to overwrite canonical identity, text, provenance, location, or Zotero metadata fields
- **THEN** materialization rejects the chunk with a structured metadata-validation error

### Requirement: Chunk metadata validation SHALL bound open-ended payloads
The materialization boundary SHALL validate metadata schema ID, allowed key namespace, JSON value shapes, size, and nesting limits before Qdrant upsert. It SHALL avoid ambiguous untagged metadata decoding.

#### Scenario: Oversized or invalid metadata is produced
- **WHEN** a specialized chunk supplies metadata outside its declared namespace or configured JSON validation limits
- **THEN** materialization rejects the chunk before SQLite state or Qdrant payload construction

### Requirement: Chunk identity SHALL distinguish provider representations
Chunk identity SHALL derive from attachment-content identity, provider/extraction identity, provider-document identity, chunker identity and configuration fingerprint, canonical location, and normalized chunk text. Equivalent attachment bytes processed by providers that produce different content or segmentation SHALL NOT be presumed to share chunk identities.

#### Scenario: Same provider representation is reindexed
- **WHEN** the same provider document is chunked with unchanged chunker configuration
- **THEN** IndexChunk identities remain stable

#### Scenario: Different providers produce different text
- **WHEN** MinerU and Zotero full text produce different normalized content for the same attachment
- **THEN** their chunk identities remain distinct even if they originate from the same attachment bytes

### Requirement: Provider artifact bundles SHALL implement shared retention contracts
The semantic storage module SHALL define the common retention and retrieval traits for provider artifact bundles. The traits SHALL expose stable artifact identity and artifact manifest/entry retrieval needed by cache and rehydration flows without requiring storage to understand provider-native types. Each provider SHALL implement the traits in its own extraction submodule.

#### Scenario: MinerU artifact bundle is retained
- **WHEN** MinerU produces a ZIP-backed artifact bundle
- **THEN** the MinerU bundle implementation exposes its stable identity and named artifacts through the shared retention traits while keeping ZIP and MinerU schema details inside `semantic::extraction::mineru`

### Requirement: Storage dispatch SHALL be trait-bounded and provider-agnostic
The semantic storage module SHALL own enum-driven runtime dispatch from configured provider kind to provider-specific retention operations. Its generic retention and retrieval helpers SHALL accept `impl RetainableArtifactBundle` or equivalent trait-bounded type parameters; the generic helpers SHALL NOT match on or deserialize provider-native document types.

#### Scenario: Configured MinerU artifacts are stored
- **WHEN** the configured provider kind is MinerU
- **THEN** storage dispatch selects the MinerU artifact implementation and invokes the common trait-bounded retention helper without exposing MinerU bundle internals to other storage code

### Requirement: Only rich extraction providers SHALL participate in artifact-bundle retention in V1
V1 artifact-bundle retention SHALL be limited to source tiers produced by a rich extraction provider. Zotero full-text and metadata-only source tiers SHALL be reconstructed from current curated Zotero domain values and SHALL NOT require a retained provider artifact bundle.

#### Scenario: Zotero full text is selected
- **WHEN** a target is indexed from Zotero full text because rich extraction is unavailable
- **THEN** the pipeline records its source-tier and content provenance without attempting provider artifact-bundle retention or retrieval

#### Scenario: Metadata-only content is selected
- **WHEN** a target is indexed from permitted metadata-only content
- **THEN** the pipeline records its source-tier and content provenance without creating or requiring an artifact bundle

### Requirement: Provider-owned renderers SHALL not affect chunk identity
A ContentProvider MAY expose deterministic renderers or derived views for its native document. Renderer identity, version, and policy SHALL be part of rendering-cache identity only and SHALL NOT change IndexChunk identity.

#### Scenario: Retrieval needs a provider text view
- **WHEN** a retrieval or MCP response needs a textual representation of provider content
- **THEN** it obtains a deterministic provider-owned rendering without requiring a shared Document projection
