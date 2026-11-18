## Why

The project intends to keep the indexing and semantic-ingestion control plane in Rust rather than in a separate Python sidecar. Document extraction providers such as MinerU produce substantially richer information than Markdown: page and reading-order structure, block kinds, bounding boxes, tables, figures, captions, equations, and provider-native artifacts. The Rust application must preserve and use that structure for chunking and provenance rather than flattening it before the quality-critical chunking step.

## What Changes

- Repurpose the previously planned sidecar scope into a Rust-owned document indexing pipeline.
- Replace the planned MinerU HTTP client and application-managed server with a local `uvx`-launched MinerU CLI extraction boundary. User-selected indexing configuration supplies supported MinerU CLI flags while the application owns input/output isolation, captures the complete output tree as a bundle, and derives structured documents from that bundle.
- Establish `semantic` as the root library module for document contracts, extraction, chunking, state, and orchestration. The separate Qdrant semantic-ingestion/retrieval change owns embedding and Qdrant contracts.
- Make each ContentProvider own its concrete content/document type and compatible chunker, while retaining lossless provider artifact bundles such as `middle.json` and ZIP outputs. **BREAKING**: the V1 shared `Document` projection and provider/chunker compatibility matrix are removed.
- Define shared Chunker, generic `ChunkProvenance<T>`, deterministic point-identity inputs, provider-owned chunk payload output, and retainable-artifact contracts. Provider-specific chunker and provenance implementations live with their ContentProvider.
- Define provider-owned chunk JSON and payload-index declarations that the Qdrant change composes with Zotero payload parts.
- Define a local extraction-artifact cache and a durable SQLite indexing-state ledger that survive application restarts.
- Add explicit `index extract`, `index add`, and `index sync` lifecycle planning. Delivery owns non-mutating `--dry-run` reports by rendering semantic orchestration plans that expose resolved work, reusable artifacts, and the selected capability configuration.
- Approved Phase-5 boundary: implement real extraction and pure/dry-run add/sync plans plus ledger lifecycle APIs tested with confirmation doubles. Non-dry add/sync requiring deferred vector execution must fail before job/state/cache writes, downloads or external mutations; genuine empty sync may still report `no_work`. Later phases of `add-qdrant-semantic-ingestion-retrieval` enable real vector execution and eventual add/sync upserts, not this phase.
- Add one centralized typed TOML configuration capability with deterministic default/file/environment/CLI precedence, strict namespaced structs, explicit secret indirection, cross-reference resolution, and immutable typed sub-config injection into delivery/Zotero/semantic capabilities.
- Generate the MinerU `content_list_v2` base ("global") and per-type ("content part") schemas reproducibly from developer-local output examples, preserving per-element-type content shapes as a discriminated union before Rust type generation; only the derived schemas are version-controlled (not the example corpus).
- Define a cache-key and invalidation model that separates Zotero attachment-freshness metadata, extraction processing, semantic mapping, chunking, rendering, and vector-sync changes without hashing complete PDF bytes for staleness detection.
- Preserve full Zotero parent/attachment metadata plus provider/chunker facts on every materialized point payload. Each indexing profile selects one explicit provider pipeline; V1 implements MinerU only and does not infer a fallback.
- Consume Zotero item and attachment values through the
  curated concrete capability/contracts established by the prerequisite
  `add-zotero-bounded-context` change; do not couple indexing to MCP schemas,
  generated SDK types, raw clients, or client-routing internals.

## Capabilities

### New Capabilities
- `document-indexing-pipeline`: Plan and execute Rust-owned extraction and indexing lifecycle stages with clear job, process, dry-run, and failure semantics.
- `ocr-chunking-abstractions`: Define reusable Rust contracts under `semantic` for provider-owned documents and chunkers, lossless artifacts, typed provenance, deterministic point inputs, and provider-owned chunk payloads.
- `sqlite-index-state-contract`: Define the durable local SQLite ledger that tracks indexing state independently of Qdrant.
- `ocr-cache-key-invalidation`: Define how cached OCR artifacts are keyed, invalidated, and reused across runs.
- `provider-pipeline-selection`: Define one explicit user-selected provider pipeline per indexing profile and its failure semantics.
- `application-configuration`: Define centralized TOML loading, source precedence, strict typed namespaces, secret resolution, profile/collection reference validation, and capability injection.
- `zotero-indexing-source-contract`: Define title/key and recursive-collection resolution, parent/attachment relationships, SDK/local-file byte access, Zotero-metadata freshness, source outcome classification, and curated model-facing Zotero payloads.
- `mineru-schema-generation`: Derive and compose the supported MinerU `content_list_v2` JSON Schema from representative developer-local provider-output examples; version-control only the regenerated base and per-type schema artifacts.

### Modified Capabilities
- `document-indexing-sidecar`: The initial MinerU type-generation contract gains
  an example-derived discriminated schema for `content_list_v2`.

## Impact

- Shifts indexing orchestration from a Python sidecar concept into the Rust application boundary.
- Depends on `uvx`-launched MinerU CLI extraction, reproducible example-derived provider schemas, Typify-generated consumed provider-document types, provider-native chunking, deterministic point/payload materialization, and local cache/state storage. Embedding generation and the shared Qdrant collection contract are supplied by `add-qdrant-semantic-ingestion-retrieval`.
- Implements the SQLx 0.9.0 SQLite adapter (there is no current rusqlite adapter to replace), with bundled SQLite, embedded migrations and checked-in `.sqlx` offline checked-query metadata. Raise Cargo MSRV from 1.88 to 1.94 to honor the pinned SQLx release; retain approved features `runtime-tokio`, `sqlite`, `sqlite-bundled`, `migrate`, `macros` with defaults disabled. Adds pinned `directories` 6.0 and `mime` 0.3 for platform paths and typed curated MIME values.
- Adds pinned `toml` 1.1 and `secrecy` 0.10 for strict typed configuration parsing and redacted resolved secrets; deliberately does not add config-rs, Figment, Confique, or dynamic reload in V1.
- Supplies the semantic corpus that later semantic-search tools query while keeping extraction providers behind integration boundaries.
- Depends on `add-zotero-bounded-context`, which follows the completed
  `refactor-zotero-library-tools-driver` change and establishes the only
  permitted Zotero dependency surface for indexing.
