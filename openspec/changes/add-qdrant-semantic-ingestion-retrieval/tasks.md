## 1. Collection contract

- [ ] 1.1 Define the initial Qdrant collection name, embedding-profile canonical vector-name validation, named dense vector contract, IndexChunk payload version fields, and configurable canonical plus namespaced chunk-metadata payload-index paths in shared semantic configuration.
- [ ] 1.2 Implement collection creation and validation logic that fails cleanly on contract mismatches.

## 2. Payload and filtering model

- [ ] 2.1 Define the Rust data model for semantic result payloads from canonical IndexChunk values, including filterable fields, canonical location, the concrete tagged provider-provenance union, namespaced chunk metadata, and preserved Zotero-native metadata; do not embed generated SDK, MCP types, or provider-local generic provenance types.
- [ ] 2.2 Create Qdrant payload indexes required for initial item, collection, attachment, provenance, and configured namespaced chunk-metadata filters.

## 3. Semantic query path

- [ ] 3.1 Implement application-managed dense embedding and Qdrant ingestion synchronization: update only the active profile's named vector for existing points, preserve other profile vectors/shared payload, remove stale profile vectors, and delete whole points only when ledger membership is empty; verify lifecycle write completion precedes ledger state updates.
- [ ] 3.2 Implement dense query embedding in Rust and issue filtered semantic queries against the active embedding profile's named vector.
- [ ] 3.3 Return semantic results with chunk text, scores, parent linkage, canonical location, and fully deserializable canonical and namespaced metadata payloads.

## 4. Forward-compatibility and validation

- [ ] 4.1 Add tests that verify collection contract mismatches are rejected before either Rust querying or Rust ingestion proceeds.
- [ ] 4.2 Document the migration path for later sparse or hybrid retrieval without changing the first dense-only contract unexpectedly.
- [ ] 4.3 Add integration tests against a real or compose-managed Qdrant instance that verify filtered dense semantic queries return the expected chunk text, metadata, and provenance.
- [ ] 4.4 Add integration tests that deliberately create an incompatible collection contract and verify both query and ingestion paths fail with structured compatibility errors.
- [ ] 4.5 Add boundary tests proving retrieval and payload code do not depend on
  Zotero transport/client types, generated SDK types, or MCP schemas.
- [ ] 4.6 Add integration tests proving broad semantic results can be narrowed by configured mixed-provider/chunker metadata filters.
- [ ] 4.7 Add payload round-trip tests for heterogeneous persisted provider-provenance variants and structured rejection of unknown provenance discriminators.
