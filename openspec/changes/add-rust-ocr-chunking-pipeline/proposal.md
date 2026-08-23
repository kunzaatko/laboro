## Why

The project intends to keep the indexing and semantic-ingestion control plane in Rust rather than in a separate Python sidecar. Document extraction providers such as MinerU produce substantially richer information than Markdown: page and reading-order structure, block kinds, bounding boxes, tables, figures, captions, equations, and provider-native artifacts. The Rust application must preserve and use that structure for chunking and provenance rather than flattening it before the quality-critical chunking step.

## What Changes

- Repurpose the previously planned sidecar scope into a Rust-owned document indexing pipeline.
- Replace the planned MinerU HTTP client and application-managed server with a local `uvx`-launched MinerU CLI extraction boundary. User-selected indexing configuration supplies supported MinerU CLI flags while the application owns input/output isolation, captures the complete output tree as a bundle, and derives structured documents from that bundle.
- Establish `semantic` as the root library module for document contracts, extraction, chunking, state, and orchestration. The separate Qdrant semantic-ingestion/retrieval change owns embedding and Qdrant contracts.
- Make each ContentProvider own its concrete content/document type and compatible chunker, while retaining lossless provider artifact bundles such as `middle.json` and ZIP outputs. **BREAKING**: the V1 shared `Document` projection and provider/chunker compatibility matrix are removed.
- Define shared Chunker, generic `ChunkProvenance<T>`, canonical IndexChunk, and retainable-artifact contracts. Provider-specific chunker and provenance implementations live with their ContentProvider; a concrete tagged provenance union is used at the SQLite/Qdrant boundary.
- Define a versioned, namespaced provider/chunker metadata map that is preserved and eligible for Qdrant filtering alongside canonical IndexChunk values.
- Define a local extraction-artifact cache and a durable SQLite indexing-state ledger that survive application restarts.
- Add explicit `index extract`, `index add`, and `index sync` lifecycle planning. Delivery owns non-mutating `--dry-run` reports by rendering semantic orchestration plans that expose resolved work, reusable artifacts, and the selected capability configuration.
- Generate the MinerU `content_list_v2` base ("global") and per-type ("content part") schemas reproducibly from developer-local output examples, preserving per-element-type content shapes as a discriminated union before Rust type generation; only the derived schemas are version-controlled (not the example corpus).
- Define a cache-key and invalidation model that separates attachment-content, extraction processing, semantic-mapping, chunking, rendering, and vector-sync changes.
- Preserve full Zotero metadata plus chunk provenance on every indexed chunk. Each user-selected indexing profile uses one explicit source mode; V1 does not infer or apply a source-priority fallback.
- Consume Zotero item, attachment, full-text, and metadata values through the
  curated concrete capability/contracts established by the prerequisite
  `add-zotero-bounded-context` change; do not couple indexing to MCP schemas,
  generated SDK types, raw clients, or client-routing internals.

## Capabilities

### New Capabilities
- `document-indexing-pipeline`: Plan and execute Rust-owned extraction and indexing lifecycle stages with clear job, process, dry-run, and failure semantics.
- `ocr-chunking-abstractions`: Define reusable Rust contracts under `semantic` for provider-owned documents and chunkers, lossless artifacts, typed provenance, canonical IndexChunks, locations, and chunk payload metadata.
- `sqlite-index-state-contract`: Define the durable local SQLite ledger that tracks indexing state independently of Qdrant.
- `ocr-cache-key-invalidation`: Define how cached OCR artifacts are keyed, invalidated, and reused across runs.
- `document-source-priority`: Define one explicit user-selected source mode per indexing profile and its failure semantics.
- `mineru-schema-generation`: Derive and compose the supported MinerU `content_list_v2` JSON Schema from representative developer-local provider-output examples; version-control only the regenerated base and per-type schema artifacts.

### Modified Capabilities
- `document-source-priority`: Zotero fallback content is acquired through the
  bounded Zotero read capability while source-tier provenance remains distinct
  from local/web backend selection.
- `document-indexing-sidecar`: The initial MinerU type-generation contract gains
  an example-derived discriminated schema for `content_list_v2`.

## Impact

- Shifts indexing orchestration from a Python sidecar concept into the Rust application boundary.
- Depends on `uvx`-launched MinerU CLI extraction, reproducible example-derived provider schemas, Typify-generated provider-document types, generic and native chunking, IndexChunk materialization, deterministic rendering, and local cache/state storage. Embedding generation and the shared Qdrant collection contract are supplied by `add-qdrant-semantic-ingestion-retrieval`.
- Supplies the semantic corpus that later semantic-search tools query while keeping extraction providers behind integration boundaries.
- Depends on `add-zotero-bounded-context`, which follows the completed
  `refactor-zotero-library-tools-driver` change and establishes the only
  permitted Zotero dependency surface for indexing.
