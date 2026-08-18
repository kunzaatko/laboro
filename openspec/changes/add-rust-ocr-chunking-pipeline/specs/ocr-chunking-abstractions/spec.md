## ADDED Requirements

### Requirement: Semantic indexing contracts SHALL live under one root semantic module
The Rust library SHALL place semantic indexing and retrieval contracts beneath a root `semantic` module. Its internal module structure SHALL separate shared document and chunk contracts, extraction providers, storage state, Qdrant retrieval, and orchestration without exposing provider-specific types across unrelated boundaries.

#### Scenario: MinerU extraction is implemented
- **WHEN** the first MinerU implementation is added
- **THEN** its provider-specific types, artifact implementation, and MinerU-specific chunker implementations live below `semantic::extraction::mineru`, while shared chunk contracts, index materialization, and retrieval code depend only on canonical semantic contracts

### Requirement: Content providers SHALL produce concrete provider documents
The indexing pipeline SHALL model a document-extraction system as a `ContentProvider`. A provider SHALL yield a concrete provider-document type and a lossless provider artifact bundle. An OCR engine is only one possible capability of a ContentProvider.

#### Scenario: MinerU is the first ContentProvider
- **WHEN** MinerU processing completes
- **THEN** the pipeline retains a concrete `MinerUDocument` typed from supported structured artifacts and a lossless bundle containing the ZIP, `middle.json`, `content_list_v2.json`, generated Markdown, and referenced derived files when supplied

#### Scenario: A later ContentProvider is introduced
- **WHEN** a future change adds a provider such as Docling or a text-only parser
- **THEN** it may define its own concrete provider document without changing the canonical indexing or Qdrant payload contracts

### Requirement: Document SHALL be a minimal portable projection
The semantic module SHALL define a concrete provider-neutral `Document` as a minimal ordered-text projection. Document SHALL require deterministic document identity and ordered text segments; it SHALL NOT require page identities, bounding boxes, hierarchy, or provider semantic kinds.

#### Scenario: Zotero full text is indexed
- **WHEN** the source tier supplies raw Zotero full text without page information
- **THEN** the pipeline represents it as a Document with ordered text and ordinal or text-range locations without inventing page or layout values

#### Scenario: A rich provider document is projected
- **WHEN** a generic chunker is selected for MinerU output
- **THEN** the pipeline may perform a versioned, fallible projection from `MinerUDocument` to Document while preserving native artifacts separately

### Requirement: Canonical locations SHALL support flat and layout-aware content
The canonical location contract SHALL always support deterministic ordered-text grounding and MAY include page anchors, bounding boxes, semantic paths, node references, or other enrichment when a provider can supply them.

#### Scenario: A text-only source creates a chunk
- **WHEN** a generic text chunker creates a chunk from a Document with no page identity
- **THEN** the chunk carries a deterministic ordinal and/or text range and leaves layout-specific fields absent

#### Scenario: A MinerU-native chunker creates a chunk
- **WHEN** a MinerU-native chunker creates a chunk from MinerUDocument
- **THEN** the chunk may carry page, bbox, block, and semantic-location enrichment in addition to deterministic ordered-text grounding

### Requirement: Chunkers SHALL support typed inputs and outputs
The internal Chunker runtime seam SHALL use associated `Input` and `Output` types and borrow its input. Each chunker SHALL expose a stable identity, version, and configuration fingerprint. The associated input type SHALL NOT be named `Source`, which is reserved elsewhere for unrelated transport and provenance concepts.

#### Scenario: Generic Document chunker is configured
- **WHEN** a built-in generic chunker is selected
- **THEN** its input type is Document and its output type is its concrete specialized chunk type

#### Scenario: MinerU-native chunker is configured
- **WHEN** a built-in MinerU layout-aware chunker is selected
- **THEN** its input type is MinerUDocument and its output type may retain MinerU-specific chunk information

### Requirement: Built-in chunker selection SHALL use enum dispatch
The runtime composition boundary SHALL select a finite built-in set of ContentProviders and chunkers through configuration enums and explicit dispatch. The pipeline SHALL NOT require a third-party plugin registry or heterogeneous `dyn Chunker` collection.

#### Scenario: A configured chunker does not accept the selected provider document
- **WHEN** the configured chunker input type is incompatible with the selected provider result
- **THEN** orchestration either selects a defined Document projection path or fails with a structured incompatible-provider-and-chunker error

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
Chunk identity SHALL derive from attachment-content identity, provider/extraction identity, provider-document or Document-projection identity, chunker identity and configuration fingerprint, canonical location, and normalized chunk text. Equivalent attachment bytes processed by providers that produce different content or segmentation SHALL NOT be presumed to share chunk identities.

#### Scenario: Same provider representation is reindexed
- **WHEN** the same provider document or Document projection is chunked with unchanged chunker configuration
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

### Requirement: Renderers SHALL derive portable retrieval views from Document
The pipeline SHALL define a synchronous DocumentRenderer seam that derives Markdown, text, HTML, or structured views from Document. Renderer identity, version, and policy SHALL be part of a rendering-cache identity but SHALL NOT change IndexChunk identity.

#### Scenario: Retrieval needs a text view for a text-only source
- **WHEN** a retrieval or MCP response needs a textual representation of a flat Document
- **THEN** it obtains a deterministic rendering without requiring provider layout metadata
