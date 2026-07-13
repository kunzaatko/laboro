## Why

The project now intends to keep the indexing and semantic-ingestion control plane in Rust rather than in a separate Python sidecar. The previous sidecar direction clarified the pipeline, but the current design preference is stronger: MinerU should run as an external OCR service, while the Rust application owns client generation, OCR orchestration, chunking, embedding, and Qdrant upserts. This keeps the application architecture more cohesive while still allowing OCR to remain an external service boundary.

## What Changes

- Repurpose the previously planned sidecar scope into a Rust-owned document indexing pipeline.
- Add a Progenitor-generated Rust SDK for the MinerU service API, similar to the planned Zotero SDK generation strategy.
- Define the first implementation phase around direct Markdown retrieval from MinerU rather than client-side reconstruction from intermediate OCR artifacts.
- Define extensible OCR and chunking abstractions so later OCR strategies can be added without redesigning the indexing contract.
- Define a local OCR artifact cache for MinerU ZIP outputs and a durable SQLite indexing-state ledger that survives application restarts.
- Define a cache-key invalidation model that separates attachment-content changes, OCR-option changes, and vector-sync changes.
- Preserve full Zotero metadata plus chunk provenance on every indexed chunk and keep the established source-priority fallback behavior.

## Capabilities

### New Capabilities
- `document-indexing-pipeline`: Ingest documents and metadata into Qdrant from Rust using a MinerU-backed OCR flow with clear job and failure semantics.
- `ocr-chunking-abstractions`: Define reusable Rust abstractions for OCR outputs, chunkable content, chunkers, and chunk payloads.
- `sqlite-index-state-contract`: Define the durable local SQLite ledger that tracks indexing state independently of Qdrant.
- `ocr-cache-key-invalidation`: Define how cached OCR artifacts are keyed, invalidated, and reused across runs.
- `document-source-priority`: Prefer OCR/Markdown-derived content for indexing while supporting Zotero full-text and metadata-only fallback modes.

### Modified Capabilities
None.

## Impact

- Shifts indexing orchestration from a Python sidecar concept into the Rust application boundary.
- Depends on MinerU service integration, Progenitor request-client generation, Rust-native chunking, embedding generation, local cache/state storage, and the shared Qdrant collection contract.
- Supplies the semantic corpus that later semantic-search tools query while keeping OCR itself behind an external service boundary.
