## Context

Exploration started with Chroma but converged on Qdrant because the project needs stronger metadata filtering, a cleaner Rust query path, and a more natural service boundary for future remote hosting. The project also established that semantic retrieval is a separate plane from Zotero-native search and that every indexed chunk must preserve full Zotero metadata plus provenance for later Rust-side post-processing. Since then, the indexing plan has also shifted: both semantic querying and semantic ingestion are now intended to live in Rust, with MinerU remaining an external OCR service.

## Goals / Non-Goals

**Goals:**
- Define Qdrant as the semantic backend and capture the collection contract shared by Rust querying and Rust ingestion.
- Specify how dense semantic queries work first, while preserving a forward path to sparse and hybrid retrieval.
- Preserve filterable identity, collection, attachment, and provenance metadata alongside the full Zotero-native payload.
- Make Qdrant responses fully deserializable in Rust.

**Non-Goals:**
- Define the OCR ingestion workflow itself.
- Replace Zotero-native metadata/full-text search.
- Commit to hybrid retrieval in the first implementation slice.

## Decisions

### Decision: Adopt Qdrant as the semantic retrieval backend
Semantic search will target Qdrant rather than Chroma.

Rationale:
- Qdrant offers stronger payload filtering, a better Rust client fit, and a clearer path to remote service operation.
- The project needs nested and array-aware filters for Zotero item, collection, and provenance data.

Alternatives considered:
- Chroma: rejected because it fit the long-term service/query shape less well.
- LanceDB or Qdrant alternatives: interesting, but Qdrant best matched the current self-hosted service and Rust-query priorities.

### Decision: Use embedding-profile-named vectors from the start
The collection contract will use a validated canonical vector name derived from the configured logical embedding model rather than unnamed dense vectors or a static `dense_v1` name. Qdrant retrieval configuration owns the vector name, dimension, and distance metric; embedding configuration owns the backend/model/routing/tokenizer details. The selected profile binding controls which named vector ingestion writes and retrieval queries.

Rationale:
- Model/profile-named vectors allow a user to switch models and later switch back without replacing the prior representation.
- The validated canonical name prevents unsafe or unstable raw model identifiers from becoming collection schema keys.

Alternatives considered:
- Unnamed dense vectors: simpler initially, but harder to evolve cleanly.

### Decision: Preserve canonical IndexChunk fields and namespaced metadata
The payload contract will include queryable canonical IndexChunk fields, a preserved Zotero-native metadata object, and provider/chunker-specific metadata under versioned namespaced paths. Valid namespaced metadata is preserved for future filter projections and payload indexes, but V1 semantic search accepts only its initial typed filter set.

Rationale:
- Users can begin with broad semantic search and refine results through provider/chunker metadata filters when needed.
- Post-processing tools need full canonical and source-specific metadata, not a lossy flattened projection.

Alternatives considered:
- Flat payload only: easier to query, but too lossy and brittle.
- Unvalidated arbitrary metadata: rejected because collisions, schema drift, and unbounded payloads would make filtering unsafe and inconsistent.

### Decision: Use one concrete shared payload and provenance model across ingestion, query, and local state
The semantic payload contract will be expressed as concrete shared Rust data structures that can be reused across Qdrant upsert/query code and local SQLite-backed indexing state, rather than as store-specific ad hoc shapes. Provider-local processing may use generic `ChunkProvenance<T>` where `T: ProviderProvenance`, but the Qdrant payload SHALL use the concrete explicitly tagged provider-provenance union produced during materialization.

Rationale:
- The same provenance and item-identity semantics must survive serialization, filtering, and local state reconciliation.
- Concrete data contracts are easier to version, hash, deserialize, and test than trait-erased schema objects.

### Decision: Make point identity deterministic from chunk identity
Qdrant point IDs will be derived deterministically from the canonical chunk identity.

Rationale:
- Idempotent upserts depend on stable point identities.
- Metadata-only resyncs should be able to update payloads without duplicating semantic records.

### Decision: Dense retrieval first, hybrid retrieval later
The first semantic capability will require dense retrieval with filters and preserve an extension path for sparse and hybrid search.

Rationale:
- Dense retrieval solves the primary semantic-search need.
- Hybrid tuning is valuable but not necessary to establish the data contract.

### Decision: Do not rely on server-side dense inference for the initial collection contract
The initial Qdrant contract will assume that dense embeddings are produced by the Rust application rather than by self-hosted Qdrant.

Rationale:
- Current research indicates that self-hosted Qdrant still expects dense embeddings to be application-side in the typical OSS deployment path.
- This keeps the collection contract valid for the intended local and self-hosted topology.

Alternatives considered:
- Treat Qdrant Cloud inference as the baseline: rejected because the current project direction favors self-hosted and compose-managed operation.

### Decision: Support two focused embedding backends in V1
V1 supports application-managed embeddings through two runtime implementations: a remote OpenAI-compatible backend, including Azure OpenAI's deployment/API-version route, and a local FastEmbed catalog backend. Each configured profile requires an explicit model; there is no default model. For local profiles, the application resolves the configured string through FastEmbed's built-in catalog metadata instead of maintaining a duplicate static allowlist. The metadata resolves model strings; FastEmbed downloads and caches model artifacts on first initialization. The embedding seam is limited to generating vectors and local token-accounting results; it does not own Qdrant collection semantics.

Remote profiles distinguish a logical model identity from Azure's deployment routing identifier. The logical model identity participates in compatibility/vector-name validation; the deployment, endpoint, and credential reference are transport configuration.

Alternatives considered:
- Direct Candle model integration: deferred because model-specific loading, pooling, normalization, and tokenizer semantics would broaden V1 substantially.
- Generic embedding provider/plugin registry: rejected for V1; two concrete runtime implementations justify a focused seam but not a provider marketplace.
- Accept arbitrary Hugging Face repository IDs as FastEmbed catalog models: rejected because a repository identifier alone does not specify compatible ONNX artifacts, tokenizer files, pooling, normalization, prefixes, or output selection.

### Decision: Use `async-openai` for remote embedding protocol integration
The V1 remote embedding backend uses a pinned `async-openai` dependency for OpenAI-compatible request/response protocol handling, custom base URL configuration, classic Azure deployment/API-version routing, API-key authentication configuration, provider retry behavior, and provider-error decoding. ZoteroMCP wraps it in a focused remote embedding adapter and does not expose `async-openai` types outside that integration boundary.

The adapter owns application-specific batching, deterministic response ordering, response count/index/vector-finiteness validation, Qdrant-dimension validation, and contextual application errors that preserve the `async-openai` error as their source. It does not hand-roll OpenAI or Azure embedding HTTP protocol behavior.

V1 Azure support is limited to the classic OpenAI-compatible deployment route with explicit endpoint, deployment ID, API version, and API-key credential reference. Microsoft Entra token acquisition/refresh and Azure-specific non-OpenAI API variants are deferred.

### Decision: Defer user-defined ONNX models behind a separate admission contract
V1 accepts local models only through FastEmbed's built-in catalog metadata. A later explicitly configured bring-your-own ONNX model mode may support trusted model artifacts, but it must declare and validate its ONNX files, tokenizer files, pooling, normalization, query/document formatting, dimension, revision, and artifact hashes. It is not implied by an arbitrary Hugging Face repository string.

### Decision: FastEmbed owns catalog-model lifecycle
For a configured FastEmbed catalog model, FastEmbed owns first-use download, cache reuse, tokenizer initialization, ONNX Runtime session creation, and execution-provider compatibility. ZoteroMCP constructs and passes `TextInitOptions` only from explicitly configured FastEmbed options; it does not create a model lifecycle state machine, cache budget, disk-space preflight, cache eviction policy, or duplicate model-error taxonomy.

After FastEmbed initializes the model, ZoteroMCP reads FastEmbed catalog metadata to validate the model dimension against the Qdrant named-vector binding. FastEmbed failures are propagated with only operation/model context at the CLI or MCP boundary, preserving the dependency error chain. The application never selects a fallback model.

### Decision: Qdrant owns retrieval vector parameters
Qdrant retrieval configuration binds an embedding profile to a canonical vector name, vector dimension, and distance metric. The embedding backend returns vectors and validates their observed dimension against that binding; it does not carry requested/actual dimension configuration or choose a similarity metric.

### Decision: Token accounting is local and explicit about uncertainty
Delivery requests token accounting from the selected embedding capability when rendering a dry-run. Known model tokenizers provide deterministic local counts. Unknown mappings produce a warning and a `cl100k_base` approximate count; neither count type is represented as a remote provider billing or request-limit guarantee. The embedding endpoint and Qdrant are not contacted during dry-run.

### Decision: Qdrant is the concrete semantic database integration
The application uses Qdrant directly for collection management, point synchronization, and semantic retrieval. This change SHALL NOT introduce a generic multi-database `VectorStore` abstraction. A focused Qdrant integration module may hide Qdrant SDK request/response types from the rest of the semantic domain, but it is not a substitute-backend seam.

Rationale:
- Qdrant is the selected and only V1 vector database.
- A generic storage abstraction would add indirection before there is a replacement need.

### Decision: Track embedding compatibility practically through the collection contract
The implementation will rely on Qdrant collection settings and a derived compatibility fingerprint of the effective collection and embedding settings, rather than inventing a parallel abstract embedding schema beyond what is needed for validation and migration decisions.

Rationale:
- The collection already encodes vector names, dimensions, and distance settings.
- A practical fingerprint is sufficient to detect when points or queries are no longer compatible with the configured collection contract.

Implementation shape:
- The application will derive a small internal compatibility model from Qdrant collection-info responses rather than reusing generated Qdrant client structs as the durable app contract.
- The compatibility model will normalize the effective vector configuration that matters for indexing and querying, including deterministic ordering for named-vector maps.

Rationale:
- Qdrant client response types are nested, generated, and include optional or inherited configuration semantics that are awkward to use as a long-lived app-level contract.
- A smaller derived model is easier to hash, version, and compare consistently across indexing and query paths.

## Risks / Trade-offs

- [Embedding contract drift between Rust indexing and Rust querying paths] → Store and validate embedding metadata in the collection contract and indexed payload.
- [Duplicating full item and chunk metadata increases storage size] → Preserve canonical and valid namespaced payloads, and make payload-index paths configurable so deployment can tune indexing cost.
- [Hybrid retrieval may force collection evolution later] → Reserve vector naming and payload conventions now so the collection can grow without redesign.
- [FastEmbed catalog support evolves with dependency upgrades] → Pin the FastEmbed version, resolve models through its installed catalog, and retain resolved model/tokenizer/normalization identity in configuration and compatibility checks.
- [A catalog model can exhaust local resources or fail after selection] → Delegate acquisition/cache/runtime behavior to FastEmbed and preserve its error chain with operation/model context; do not select a fallback model.
- [Approximate fallback token counts can understate provider limits] → Mark `cl100k_base` fallback results approximate and leave request-limit enforcement to the executing backend.
- [A compatibility fingerprint may be too coarse if derived inconsistently] → Define the fingerprint inputs centrally in the shared contract module and reuse them for both indexing and query validation.

## Migration Plan

1. Define the canonical Qdrant collection contract, embedding-profile vector naming, and versioning.
2. Create dense-only embedding, ingestion synchronization, and query flows against that contract.
3. Add payload indexes for the initial identity/source-mode filter keys; defer provider/provenance/page/chunk-metadata filter projections.
4. Introduce sparse or hybrid retrieval later using named-vector expansion or collection migration as needed.

Rollback remains possible by keeping the vector backend behind a separate semantic-search capability boundary.
