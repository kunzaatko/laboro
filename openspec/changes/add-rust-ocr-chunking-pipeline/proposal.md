## Why

The project intends to keep the indexing and semantic-ingestion control plane in Rust rather than in a separate Python sidecar. Document extraction providers such as MinerU produce substantially richer information than Markdown: page and reading-order structure, block kinds, bounding boxes, tables, figures, captions, equations, and provider-native artifacts. The Rust application must preserve and use that structure for chunking and provenance rather than flattening it before the quality-critical chunking step.

## What Changes

- Repurpose the previously planned sidecar scope into a Rust-owned document indexing pipeline.
- Define a small handwritten MinerU HTTP client for the four served endpoints (`POST /file_parse`, `POST /tasks`, `GET /tasks/{task_id}`, and `GET /tasks/{task_id}/result`) and a Tokio-supervised local `uvx` runtime mode, eliminating Docker as a normal MinerU deployment requirement.
- Establish `semantic` as the root library module for semantic indexing and retrieval, including document contracts, extraction, chunking, state, Qdrant payloads, and orchestration.
- Define a minimal portable `Document` for ordered text-only content alongside concrete provider-native documents such as `MinerUDocument`, while retaining lossless provider artifact bundles such as `middle.json` and ZIP outputs.
- Define shared Chunker, specialized-chunk, canonical IndexChunk, renderer, and retainable-artifact contracts; provider-specific chunker and artifact implementations live with their ContentProvider so later providers such as Docling can be compared.
- Define a versioned, namespaced provider/chunker metadata map that is preserved and eligible for Qdrant filtering alongside canonical IndexChunk values.
- Define a local extraction-artifact cache and a durable SQLite indexing-state ledger that survive application restarts.
- Define a cache-key and invalidation model that separates attachment-content, extraction processing, semantic-mapping, chunking, rendering, and vector-sync changes.
- Preserve full Zotero metadata plus chunk provenance on every indexed chunk and keep the established source-priority fallback behavior.
- Consume Zotero item, attachment, full-text, and metadata values through the
  curated concrete capability/contracts established by the prerequisite
  `add-zotero-bounded-context` change; do not couple indexing to MCP schemas,
  generated SDK types, raw clients, or client-routing internals.

## Capabilities

### New Capabilities
- `document-indexing-pipeline`: Ingest documents and metadata into Qdrant from Rust using document-extraction providers with clear job, process, and failure semantics.
- `ocr-chunking-abstractions`: Define reusable Rust contracts under `semantic` for minimal Documents, concrete provider documents, lossless artifacts, typed chunkers, canonical IndexChunks, renderers, and chunk payload metadata.
- `sqlite-index-state-contract`: Define the durable local SQLite ledger that tracks indexing state independently of Qdrant.
- `ocr-cache-key-invalidation`: Define how cached OCR artifacts are keyed, invalidated, and reused across runs.
- `document-source-priority`: Prefer ContentProvider extraction while supporting Zotero full-text Document and metadata-only fallback modes.

### Modified Capabilities
- `document-source-priority`: Zotero fallback content is acquired through the
  bounded Zotero read capability while source-tier provenance remains distinct
  from local/web backend selection.

## Impact

- Shifts indexing orchestration from a Python sidecar concept into the Rust application boundary.
- Depends on MinerU service integration and local process supervision, Typify-generated provider-document types, a small manual HTTP client, generic and native chunking, IndexChunk materialization, deterministic rendering, embedding generation, local cache/state storage, and the shared Qdrant collection contract.
- Supplies the semantic corpus that later semantic-search tools query while keeping extraction providers behind integration boundaries.
- Depends on `add-zotero-bounded-context`, which follows the completed
  `refactor-zotero-library-tools-driver` change and establishes the only
  permitted Zotero dependency surface for indexing.
