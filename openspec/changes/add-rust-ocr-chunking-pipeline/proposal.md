## Why

The project intends to keep the indexing and semantic-ingestion control plane in Rust rather than in a separate Python sidecar. Document extraction providers such as MinerU produce substantially richer information than Markdown: page and reading-order structure, block kinds, bounding boxes, tables, figures, captions, equations, and provider-native artifacts. The Rust application must preserve and use that structure for chunking and provenance rather than flattening it before the quality-critical chunking step.

## What Changes

- Repurpose the previously planned sidecar scope into a Rust-owned document indexing pipeline.
- Add a Progenitor-generated Rust SDK for the MinerU service API and a Tokio-supervised local `uvx` runtime mode, eliminating Docker as a normal MinerU deployment requirement.
- Define a provider-neutral `RichDocument` semantic representation mapped initially from MinerU `content_list_v2`, while retaining lossless provider-native artifact bundles such as `middle.json` and ZIP outputs.
- Define deterministic renderers for Markdown, text, HTML, and structured retrieval views; renderings are retrieval surfaces, not the primary chunking input.
- Define extensible document-extraction-provider, chunker, and renderer seams so later providers such as Docling can be compared without redesigning the indexing contract.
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
- `ocr-chunking-abstractions`: Define reusable Rust contracts for rich semantic documents, lossless provider artifacts, chunkers, renderers, and chunk payloads.
- `sqlite-index-state-contract`: Define the durable local SQLite ledger that tracks indexing state independently of Qdrant.
- `ocr-cache-key-invalidation`: Define how cached OCR artifacts are keyed, invalidated, and reused across runs.
- `document-source-priority`: Prefer rich extraction-derived content for indexing while supporting Zotero full-text and metadata-only fallback modes.

### Modified Capabilities
- `document-source-priority`: Zotero fallback content is acquired through the
  bounded Zotero read capability while source-tier provenance remains distinct
  from local/web backend selection.

## Impact

- Shifts indexing orchestration from a Python sidecar concept into the Rust application boundary.
- Depends on MinerU service integration and local process supervision, Progenitor request-client generation, RichDocument mapping, structure-aware chunking, deterministic rendering, embedding generation, local cache/state storage, and the shared Qdrant collection contract.
- Supplies the semantic corpus that later semantic-search tools query while keeping extraction providers behind integration boundaries.
- Depends on `add-zotero-bounded-context`, which follows the completed
  `refactor-zotero-library-tools-driver` change and establishes the only
  permitted Zotero dependency surface for indexing.
