## Why

The project needs a semantic retrieval layer that better fits a Rust query path, rich metadata filtering, and future remote hosting than the previously considered Chroma design. Qdrant provides a stronger service boundary, stronger filtering, and a cleaner long-term path for dense and later hybrid retrieval over Zotero-derived document chunks.

## What Changes

- Introduce Qdrant as the single vector database for semantic ingestion and retrieval.
- Define the shared embedding lifecycle and Qdrant collection contract for model-named vectors, a canonical IndexChunk payload that preserves provider/chunker metadata for future filter projections, the initial V1 typed filter set, and migration/versioning expectations.
- Support FastEmbed-managed catalog local embeddings and configured OpenAI-compatible endpoints, including Azure OpenAI deployment routing, while keeping embedding generation separate from direct Qdrant integration.
- Use the pinned `async-openai` Rust client for remote OpenAI-compatible/Azure embedding protocol behavior; the generated Zotero SDK constraint remains limited to Zotero transport.
- Provide deterministic local token accounting for delivery dry-run reports, including an explicit approximate fallback when the configured model tokenizer is unknown.
- Add a semantic search capability that is separate from Zotero-native metadata/full-text search.
- Define dense embedding, point synchronization, and query behavior for Rust, plus collection compatibility requirements shared by Rust ingestion and Rust querying.
- Reserve a forward path for sparse and hybrid retrieval without making it mandatory for the first implementation.
- Consume canonical Zotero-derived metadata and provenance values from the
  prerequisite bounded Zotero/indexing contracts rather than generated SDK or
  MCP schema types.

## Capabilities

### New Capabilities
- `semantic-search`: Ingest materialized chunks through application-managed embeddings and query Qdrant from the Rust MCP using dense semantic retrieval with metadata filters and chunk provenance in results.
- `qdrant-collection-contract`: Define the Qdrant collection, vector naming, payload schema, and indexing rules shared by Rust querying and Rust ingestion.

### Modified Capabilities
None.

## Impact

- Affects the Qdrant vector database and the Rust-owned ingestion and query paths.
- Adds `async-openai` for remote embedding transport; existing `reqwest`/generated-SDK routing for Zotero remains unchanged.
- Depends on Qdrant collection contracts, Rust-side embedding generation, and shared semantic-module IndexChunk/payload contracts. Embedding, Qdrant ingestion, and retrieval are semantic-module capabilities; delivery remains a thin adapter.
- Creates the semantic retrieval plane that complements, but does not replace, Zotero-native search.
- Depends on `add-zotero-bounded-context` and
  `add-rust-ocr-chunking-pipeline` for concrete Zotero-derived indexing values;
  Qdrant code does not own or access Zotero transport/client behavior.
