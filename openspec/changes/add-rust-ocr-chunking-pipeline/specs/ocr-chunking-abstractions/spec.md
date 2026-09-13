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
- **WHEN** a future change adds another extraction provider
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
The V1 semantic model SHALL NOT require a shared provider-neutral Document type or force a ContentProvider to project its native document before chunking. A later provider change SHALL define its own concrete document and provider-owned chunker. A shared projection MAY be introduced only when a concrete provider-neutral consumer requires it.

#### Scenario: Rich provider content is indexed
- **WHEN** MinerU structured output is available
- **THEN** `MineruChunker` consumes `MineruDocument` directly without a required intermediate shared document projection

### Requirement: Canonical locations SHALL support flat and layout-aware content
The canonical location contract SHALL always support deterministic ordered-text grounding and MAY include page anchors, bounding boxes, semantic paths, node references, or other enrichment when a provider can supply them. Every serialized provider field SHALL use one canonical name and stable JSON type/cardinality. MinerU SHALL use plural array-valued `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types` even for one value. Bounding-box entries SHALL preserve extracted `{ page, bbox }` pairs and semantic paths SHALL be lists of path lists; a provider-owned chunk MAY aggregate multiple source nodes without emitting singular-key alternatives.

#### Scenario: A MinerU-native chunker creates a chunk
- **WHEN** a MinerU-native chunker creates a chunk from MinerUDocument
- **THEN** the chunk may carry multiple pages, page-associated bounding boxes, blocks, semantic paths, and node references in addition to deterministic ordered-text grounding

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
The shared `Chunker` trait, specialized-chunk materialization contract, `PointIdentityInputs`, and payload-part contracts SHALL live in common semantic modules. A ContentProvider-specific chunker and payload materializer SHALL live within that provider's extraction submodule and SHALL implement the shared behavior seams. There SHALL NOT remain a cross-provider shared durable Qdrant payload contract.

#### Scenario: MinerU layout chunker is compiled
- **WHEN** a MinerU-specific layout-aware chunker is added
- **THEN** it is defined under `semantic::extraction::mineru` and implements shared chunk contracts without causing generic semantic storage or retrieval modules to import MinerU types

### Requirement: Specialized chunks SHALL materialize as provider-owned chunk payload parts
Every chunker output SHALL convert through a validated boundary into deterministic Qdrant point-identity inputs, one provider-owned payload version, and one provider-owned flat JSON `chunk` object before SQLite state, embedding, or Qdrant code consumes it. The chunk object SHALL include `content` and deterministic `ordinal` plus fixed-cardinality provider/chunker fields such as `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types` when available. It SHALL NOT include a duplicate chunk ID.

The `chunk` object SHALL NOT expose `ProviderId`, extraction-processing identity, provider-document identity, parser-schema identity, chunker identity/configuration digest, cache key, or artifact references. Those values belong to point-identity inputs and ledger provenance; the payload contains only agent-useful chunk content and source-structure facts.

#### Scenario: MinerU-specific chunk is indexed
- **WHEN** a MinerU-native chunker emits a specialized chunk
- **THEN** the materialization boundary validates its flat chunk payload and point-identity inputs without requiring retrieval or storage code to interpret MinerU types

### Requirement: Provider-specific provenance SHALL remain provider-owned
Provider-local specialized chunks SHALL use `ChunkProvenance<T>` where `T` implements the common `ProviderProvenance` behavior. Materialization SHALL project provider-local provenance and location facts into the provider-owned flat chunk payload while retaining the provider/extraction/chunker identities required by orchestrator invalidation and deterministic point identity.

#### Scenario: MinerU chunk provenance is materialized
- **WHEN** a MinerU-native chunk is materialized
- **THEN** its typed MinerU provenance supplies common provenance behavior during materialization and its relevant facts are represented in the MinerU-owned chunk payload

#### Scenario: A later built-in provider is introduced
- **WHEN** a future provider is added to the application
- **THEN** it defines its provider-local provenance and flat chunk-payload projection before its chunks can be stored or retrieved

### Requirement: Chunk payload providers SHALL advertise Qdrant indexes
Each provider/chunker materializer SHALL provide its payload version, flat JSON chunk object, and zero or more absolute field-path/Qdrant-index-schema declarations for chunk fields it owns. It MAY return the approved pinned Qdrant index-schema value types but SHALL NOT construct a Qdrant client, inspect a collection, or execute a mutation.

#### Scenario: MinerU chunk metadata is materialized
- **WHEN** a MinerU-native chunk includes content kinds, page span, table, equation, code, footnote, or block-reference information
- **THEN** the materialized flat chunk object stores those values and MinerU advertises any Qdrant indexes it requires for them

#### Scenario: Metadata conflicts with canonical fields
- **WHEN** specialized chunk materialization attempts to write outside its reserved `chunk` root or overwrite another payload provider's root
- **THEN** materialization rejects the chunk with a structured metadata-validation error

### Requirement: Chunk payload materialization SHALL require an object
The materialization boundary SHALL require the provider-owned chunk fragment to be a JSON object rooted under `chunk`.

#### Scenario: Invalid chunk payload is produced
- **WHEN** a specialized chunk supplies a non-object fragment or violates its provider-owned fixed field contract
- **THEN** materialization rejects the chunk before SQLite state or Qdrant payload construction

### Requirement: Deterministic point identity SHALL distinguish chunk outputs by ordinal
Qdrant point identity SHALL derive from configured Zotero library identity, stable parent and attachment keys, `AttachmentFreshnessIdentity`, provider/extraction identity, provider-document identity, chunker identity/configuration fingerprint, and deterministic `usize` output ordinal. Payload fields, normalized content, full location enrichment, other Zotero metadata, and Qdrant collection name SHALL NOT affect point identity. Batch materialization SHALL reject duplicate ordinals and use checked conversion to the platform-independent UUID encoding; it SHALL NOT saturate.

#### Scenario: Same provider representation is reindexed
- **WHEN** the same provider document is chunked with unchanged chunker configuration
- **THEN** its Qdrant point identities remain stable

#### Scenario: One provider run emits multiple chunks
- **WHEN** one provider/chunker run emits chunks with different ordinals
- **THEN** those chunks receive distinct deterministic Qdrant point identities

### Requirement: Provider artifact bundles SHALL implement shared retention contracts
The semantic storage module SHALL define the common retention and retrieval traits for provider artifact bundles. The traits SHALL expose stable artifact identity and artifact manifest/entry retrieval needed by cache and rehydration flows without requiring storage to understand provider-native types. Each provider SHALL implement the traits in its own extraction submodule.

#### Scenario: MinerU artifact bundle is retained
- **WHEN** MinerU produces a ZIP-backed artifact bundle
- **THEN** the MinerU bundle implementation exposes its stable identity and named artifacts through the shared retention traits while keeping ZIP and MinerU schema details inside `semantic::extraction::mineru`

### Requirement: Storage dispatch SHALL be trait-bounded and provider-agnostic
The semantic storage module SHALL own closed runtime dispatch from stable configured `ProviderId` to provider-specific retention operations. Its generic retention and retrieval helpers SHALL accept `impl RetainableArtifactBundle` or equivalent trait-bounded type parameters; the generic helpers SHALL NOT match on or deserialize provider-native document types. V1 dispatch has the sole value `ProviderId::Mineru`.

#### Scenario: Configured MinerU artifacts are stored
- **WHEN** the configured provider ID is `ProviderId::Mineru`
- **THEN** storage dispatch selects the MinerU artifact implementation and invokes the common trait-bounded retention helper without exposing MinerU bundle internals to other storage code

### Requirement: V1 provider profiles SHALL retain their provider artifact bundles
The MinerU V1 provider SHALL retain its lossless provider artifact bundle through the shared retention contracts. Later providers SHALL define their retention behavior in later changes.

#### Scenario: MinerU extraction succeeds
- **WHEN** the configured MinerU provider returns a validated lossless artifact bundle
- **THEN** semantic storage retains the bundle through the shared retention contract before extraction-stage completion is committed

### Requirement: Provider-owned renderers SHALL not affect chunk identity
A ContentProvider MAY expose deterministic renderers or derived views for its native document. Renderer identity, version, and policy SHALL be part of rendering-cache identity only and SHALL NOT change `PointIdentityInputs` or the derived Qdrant point UUID.

#### Scenario: Retrieval needs a provider text view
- **WHEN** a retrieval or MCP response needs a textual representation of provider content
- **THEN** it obtains a deterministic provider-owned rendering without requiring a shared Document projection
