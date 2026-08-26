## 1. Collection contract

- [ ] 1.1 Define stable configuration-owned Qdrant collection naming, embedding-profile-to-vector bindings (canonical model-derived vector name, Qdrant-owned dimension and distance), and versioned compatibility manifests; verify missing model or incompatible profile/vector configuration fails before work begins.
- [ ] 1.2 Implement collection creation and validation logic that fails cleanly on contract mismatches.

## 2. Payload and filtering model

- [ ] 2.1 Define the Rust data model for semantic result payloads from canonical IndexChunk values, including filterable fields, canonical location, the concrete tagged provider-provenance union, namespaced chunk metadata, and preserved Zotero-native metadata; do not embed generated SDK, MCP types, or provider-local generic provenance types.
- [ ] 2.2 Create and validate Qdrant payload indexes only for initial library, item, attachment, collection, and source-mode filter projections; verify canonical provider/provenance/page/chunk metadata remains round-trippable but is not a V1 indexed filter.

## 3. Embedding and ingestion path

- [ ] 3.1 Add and justify a pinned `async-openai` dependency, then implement the focused embedding seam with configured OpenAI-compatible/Azure OpenAI and dynamically resolved FastEmbed catalog local backends; require explicit model configuration, delegate catalog-model download/cache/tokenizer/ONNX/execution-provider lifecycle to FastEmbed, preserve provider error chains with operation/profile/model context, and verify each backend's vectors against the Qdrant-owned binding.
- [ ] 3.1a Pass through explicitly configured FastEmbed initialization options (cache directory, download progress, thread count, execution provider) without adding application cache admission, disk preflight, eviction, or model-lifecycle state; verify first-use FastEmbed download/cache reuse and transparent initialization failures.
- [ ] 3.1b Implement the `async-openai` remote adapter with OpenAI-compatible base URL/model/API-key routing and classic Azure endpoint/deployment/API-version/API-key routing; verify incomplete Azure configuration fails before a request and no client types leak beyond the adapter.
- [ ] 3.1c Implement remote embedding batching with deterministic reassembly, returned-count/index/finiteness validation, Qdrant-dimension validation, and source-preserving contextual errors; verify mocked OpenAI/Azure URL/header/query construction, retryable versus permanent failures, malformed responses, and dimension mismatches.
- [ ] 3.2 Implement deterministic local token accounting for delivery dry-run: known tokenizer counts, warning plus approximate `cl100k_base` fallback for unknown mappings, and no embedding/Qdrant network calls; verify both outcomes.
- [ ] 3.3 Implement application-managed dense embedding and Qdrant ingestion synchronization as a semantic capability: consume the orchestrator-owned `VectorSyncPlan`, update only the active profile's named vector for existing points, preserve other profile vectors/shared payload, remove stale profile vectors, delete whole points only when plan membership is empty, and return confirmed operations without reading or writing the ledger; verify the orchestrator commits ledger state only after those confirmed operations.
- [ ] 3.3a Implement orchestrator-supplied payload-metadata-refresh operations that update the shared payload for existing deterministic point IDs while preserving all named vectors and avoiding extraction, chunking, and embedding; verify confirmed results are returned without ledger access.
- [ ] 3.4 Implement dense query embedding in Rust and issue typed-filter semantic queries against the active embedding profile's named vector.
- [ ] 3.5 Return semantic results with chunk text, scores, parent linkage, canonical location, and fully deserializable canonical and namespaced metadata payloads without embedding-profile/vector implementation details.

## 4. Forward-compatibility and validation

- [ ] 4.1 Add tests that verify collection contract mismatches are rejected before either Rust querying or Rust ingestion proceeds.
- [ ] 4.2 Document the migration path for later sparse or hybrid retrieval without changing the first dense-only contract unexpectedly.
- [ ] 4.3 Add integration tests against a real or compose-managed Qdrant instance that verify filtered dense semantic queries return the expected chunk text, metadata, and provenance.
- [ ] 4.4 Add integration tests that deliberately create an incompatible collection contract and verify both query and ingestion paths fail with structured compatibility errors.
- [ ] 4.5 Add boundary tests proving retrieval and payload code do not depend on
  Zotero transport/client types, generated SDK types, or MCP schemas.
- [ ] 4.6 Add request-validation tests proving only the initial typed filters are accepted and provider/provenance/page/chunk-metadata filters fail clearly while their payload values remain preserved for a later change.
- [ ] 4.7 Add payload round-trip tests for heterogeneous persisted provider-provenance variants and structured rejection of unknown provenance discriminators.
