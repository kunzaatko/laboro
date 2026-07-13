## Context

The design direction has shifted from a Python indexing sidecar to a Rust-owned ingestion pipeline. Recent exploration showed three important things:

1. MinerU can be treated as an external HTTP service and already exposes a parsing API that fits a Rust client integration.
2. The local MinerU OpenAPI file is good enough to generate request-side Rust client scaffolding with Progenitor, but it leaves all success response bodies untyped (`schema: {}`), so response parsing must be wrapped manually.
3. Rust-native chunking is now plausible with a Markdown-aware splitter, which removes a major reason for keeping ingestion orchestration in Python.
4. Live probing of the MinerU service showed that completed JSON results can return direct Markdown, while ZIP results contain richer artifacts such as `*.md`, `*_middle.json`, `*_model.json`, and `*_content_list*.json` that are valuable to cache even if phase 1 only consumes Markdown.

The result is a simpler target architecture: Rust owns indexing orchestration, while MinerU remains an external OCR/Markdown provider.

The intended Rust implementation shape is now more explicit: the application will be a single Rust binary that exposes separate `mcp` and `index` subcommands. Those subcommands will share internal service layers and contracts rather than calling one another through the MCP tool surface.

## Goals / Non-Goals

**Goals:**
- Define the Rust indexing pipeline and its responsibilities.
- Define the first MinerU integration slice around direct Markdown retrieval.
- Capture source-priority rules for MinerU Markdown, Zotero full-text, and metadata-only fallback.
- Define extensible OCR/chunking abstractions that allow new OCR strategies later.
- Define where OCR artifacts and restart-safe indexing state live on disk.
- Define how cached OCR artifacts are keyed and invalidated.
- Ensure indexing output matches the shared semantic collection contract.

**Non-Goals:**
- Define the Rust semantic-query behavior in detail.
- Bind the architecture permanently to MinerU as the only possible OCR backend.
- Require client-side reconstruction from MinerU intermediate outputs in the first implementation slice.

## Decisions

### Decision: Move ingestion orchestration into Rust
The indexing pipeline will be implemented in Rust rather than in a separate Python sidecar.

Rationale:
- The project prefers a Rust-owned control plane.
- Qdrant collection management, payload construction, and retrieval are already stronger fits in Rust.
- A Rust-owned ingestion path reduces cross-language contract drift between indexing and retrieval.

Alternatives considered:
- Independent Python sidecar: rejected because the current direction favors one primary implementation language.

### Decision: Use one Rust binary with separate `mcp` and `index` subcommands
The application will be implemented as one Rust binary that exposes a long-running `mcp` subcommand and a separately invokable `index` subcommand.

Rationale:
- The project wants one coherent Rust toolchain for the whole Zotero context pipeline.
- Separate subcommands keep operational responsibilities clear without splitting the architecture into separate applications too early.
- Cache ownership, SQLite state ownership, and shared contracts remain easier to keep aligned inside one binary.

Alternatives considered:
- Separate Rust services from the start: rejected because it adds process boundaries before the internal contracts are stable.

The architectural split of concerns is:
- `mcp`: serve the MCP interface over the configured transport.
- `index`: manage the local RAG index lifecycle and synchronization behavior.

### Decision: Start with a single crate implementation
The first Rust implementation will start as a single crate rather than as a workspace of internal crates.

Rationale:
- The architecture is now coherent enough to share one binary and one internal module tree.
- Starting with one crate reduces ceremony while the concrete contracts are still being proven.
- Internal boundaries can still be expressed through modules and traits without committing to crate boundaries too early.

Alternatives considered:
- Start as a multi-crate workspace: deferred until there is clear evidence that compile boundaries or reuse justify it.

### Decision: Treat MinerU as an external OCR/Markdown service
The system will call MinerU over its served API rather than embedding MinerU logic locally.

Rationale:
- MinerU is already Python-native and exposes a service interface suitable for external orchestration.
- This preserves OCR flexibility without forcing Python orchestration into the core application.

Alternatives considered:
- Client-side output generation from MinerU intermediate artifacts in phase 1: rejected because it adds avoidable complexity before the basic flow is proven.

### Decision: Generate the MinerU SDK with Progenitor and wrap responses in a domain layer
The MinerU client layer will be generated from `openapi/miner-u-api.json` using Progenitor, but the Rust integration will add manual response parsing on top of the generated client because the OpenAPI response schemas are untyped.

Rationale:
- Progenitor still gives consistent request modeling, endpoint wiring, and future schema-alignment benefits.
- The schema currently describes multipart request bodies well but leaves success responses as generic objects.

Alternatives considered:
- Fully handwritten MinerU client: rejected because it duplicates what Progenitor can already generate reliably from the request-side schema.

### Decision: Use shared internal services beneath CLI and MCP adapters
The Rust implementation will define shared internal service layers for Zotero access, OCR orchestration, indexing state, and semantic retrieval. The CLI subcommands and MCP tool handlers will act as thin adapters over those services.

Rationale:
- This avoids duplicated business logic between the `mcp` and `index` entry points.
- The indexing pipeline needs direct access to Zotero read services without routing through the MCP tool surface.
- Shared service boundaries reduce drift between planning changes that all depend on the same data contracts.

Alternatives considered:
- Let internal components call MCP tools: rejected because it turns the public tool surface into an unnecessary internal RPC layer.

### Decision: The `index` concern exposes `add` and `sync` workflows with selectors
The first indexing CLI surface will distinguish between explicit indexing requests and synchronization of already-indexed content.

Initial commands:
- `index add` for explicit indexing/upsert requests
- `index sync` for synchronization of previously indexed content

Initial selectors:
- `--collection <name>` to target all items in a Zotero collection
- `--item <id-or-key>` to target a specific item
- `--all` on `index add` to index or upsert the full library

Default behavior:
- `index sync` without selectors syncs every item currently represented in the local index state

Rationale:
- The indexing concern is operationally distinct from serving MCP requests.
- The selector model gives a usable first indexing surface without committing yet to every future operational subcommand.

### Decision: Phase 1 uses synchronous direct Markdown retrieval
The first implementation slice will use MinerU's synchronous parse endpoint and request final Markdown directly.

Rationale:
- `/file_parse` is the simplest path to prove the OCR-to-chunk pipeline.
- The OpenAPI explicitly models `return_md`, `response_format_zip`, and `client_side_output_generation`; phase 1 can stay on the simplest path by requesting Markdown directly with client-side generation disabled.

Alternatives considered:
- Async task orchestration first: deferred until the basic ingestion contract is working.
- ZIP-based response handling first: deferred unless the direct JSON response proves inadequate.

### Decision: The OCR transport abstraction must support both sync and async MinerU flows
The OCR integration layer will support both synchronous parse requests and asynchronous task-based requests, even though phase 1 will primarily consume direct Markdown from the synchronous path.

Rationale:
- The live service exposes both `/file_parse` and `/tasks/.../result` as meaningful transport modes.
- Async tasks are a natural fit for larger documents and for retrieving ZIP artifact bundles.
- Supporting both at the abstraction boundary avoids coupling future cache and retry behavior to only one transport style.

Alternatives considered:
- Sync-only abstraction: rejected because it would make later ZIP-oriented or long-running OCR flows awkward.

### Decision: Use traits selectively at runtime seams and concrete types for shared data contracts
The Rust architecture will use trait-based abstractions for runtime-selectable behaviors such as OCR transport backends, chunkers, and storage adapters, but it will use concrete shared structs and enums for persisted or serialized contracts such as provenance, normalized OCR outputs, SQLite records, and Qdrant payloads.

Rationale:
- External research indicates that pervasive trait-object use is a poor fit for schema-bearing data and persistence boundaries.
- Concrete data contracts are easier to serialize, migrate, debug, and share across SQLite, Qdrant, and MCP-facing layers.
- Trait-based seams remain useful where runtime behavior selection is genuinely needed.

Alternatives considered:
- Use trait objects broadly for most cross-layer contracts: rejected because it hides schema, complicates serialization, and increases object-safety friction.

### Decision: Introduce extensible OCR and chunking abstractions from the start
The Rust indexing pipeline will define abstractions that preserve later extension paths without forcing every later OCR strategy to match MinerU-specific types.

Planned abstraction boundaries:
- An OCR integration layer that produces an `OcrArtifactBundle` domain object.
- A normalized `OcrOutput` domain object projected from the cached or fetched artifact bundle.
- A first concrete `RawMarkdownOcrOutput` type representing Markdown returned directly from MinerU.
- `OcrOutput` implementations that satisfy a `Chunkable` contract and expose a typed chunk-location surface.
- A `Chunker` abstraction that accepts `Chunkable` input and returns a list of `Chunk` values.
- `Chunk` values that carry chunk text, a typed inner chunk-location value produced from the `Chunkable`/`Chunker` combination, and inherited Zotero metadata.

Rationale:
- The user wants later OCR strategies to be pluggable without reworking downstream chunking and indexing flows.
- Metadata propagation must happen at the chunk boundary, not as an afterthought.

Phase-1 location model:
- normalized Markdown byte or span offsets produced by the phase-1 `Chunkable` implementation

Future evolution:
- richer chunk-location variants may include structured layout references such as bbox/span identifiers or other layout-node identities without changing the role of `Chunk` itself.

Alternatives considered:
- Hard-code MinerU Markdown straight into one indexing function: rejected because it makes later OCR substitutions costly.

### Decision: Cache MinerU ZIP artifacts, consume Markdown first
The system will treat the MinerU ZIP output as the primary cached OCR artifact bundle while allowing phase-1 indexing to consume only the final Markdown surface.

Rationale:
- Live endpoint probing showed that ZIP results contain richer artifacts that may support later structure-aware chunking or debugging.
- Caching the ZIP preserves future flexibility without forcing phase 1 to parse richer intermediate structures.
- Markdown remains the simplest initial `RawMarkdownOcrOutput` surface.

Implementation note:
- The ZIP is the canonical cached OCR artifact.
- Extracted or materialized files such as Markdown are derivable from that canonical artifact and do not need to be treated as the primary cache identity.

Alternatives considered:
- Cache Markdown only: rejected because it discards useful derived artifacts returned by the service.

### Decision: Use platform-aware local storage semantics
The system will store regenerable OCR artifacts under the OS cache directory and will store the durable SQLite indexing-state ledger under the OS state directory when available, falling back to a local data directory on targets where `state_dir` is unavailable.

Rationale:
- OCR ZIPs are large, regenerable artifacts and fit cache semantics.
- SQLite indexing state is restart-safe local truth and should be more durable than cache.
- On macOS and Windows, `directories` does not provide a usable `state_dir`, so target-aware fallback behavior is required.

Alternatives considered:
- Put both cache and state in the data directory: simpler, but it collapses two different durability classes.

### Decision: Cache keys must include source bytes plus OCR processing identity
The OCR cache key will include attachment content identity together with MinerU options and MinerU version.

Rationale:
- The same attachment bytes may yield different OCR outputs under different backends or parsing options.
- Cache reuse must remain correct across MinerU upgrades.
- This separates OCR cache invalidation from metadata-only resyncs.

### Decision: Preserve full metadata on every chunk
Each upserted Qdrant point will include full Zotero metadata and provenance, even though only part of that payload will be indexed for filtering.

Rationale:
- Downstream Rust tools need full deserialization and document lineage.
- Reconstructing missing metadata later would add brittle joins and network lookups.

### Decision: Use one canonical provenance model across SQLite and Qdrant
The indexing ledger and the Qdrant payload contract will share the same provenance domain model rather than maintaining separate provenance shapes per store.

Rationale:
- Provenance needs to mean the same thing in restart-safe state and semantic retrieval results.
- Shared provenance types reduce drift between local state, payload filtering, and result rendering.

Purpose of the provenance model:
- Provenance is primarily an invalidation and synchronization contract.
- It records which source state and which OCR-processing identity a semantic record depends on.
- It is not the primary carrier of attachment bundle paths, chunk location, or full Zotero metadata.

Nested provenance shape:
- `content_provenance`: which Zotero item/attachment/version or equivalent source identity the record depends on
- `ocr_provenance`: which OCR pipeline implementation and OCR-processing identity produced the source text surface

Not part of provenance:
- artifact bundle references
- chunk location values
- the full Zotero metadata object already attached elsewhere on the chunk/payload

### Decision: Derive Qdrant point IDs deterministically from chunk identity
Chunk identity will be deterministic, and the Qdrant point ID will be derived from that chunk identity so upserts remain idempotent.

Rationale:
- Reindexing unchanged content should update existing points rather than create duplicates.
- Metadata-only updates can reuse the same point identities while refreshing payload fields.

Phase-1 chunk identity basis:
- attachment-content identity
- OCR processing identity
- chunker version
- phase-1 chunk-location value based on normalized Markdown byte/span positions exposed by the `Chunkable` implementation

Future evolution:
- richer OCR outputs may extend this identity basis with more structured chunk-location variants such as bbox/span identifiers or layout-node identities.

### Decision: Treat metadata-only Zotero changes as payload-resync events
When Zotero metadata changes without invalidating the attachment-content identity or OCR processing identity, the system will refresh Qdrant payload metadata without rerunning OCR or changing chunk identities.

Rationale:
- This preserves expensive OCR work and stable semantic identities.
- It aligns the SQLite state ledger with the intended fallback and cache-invalidation rules.

Implementation note:
- The initial payload-resync mechanism will use a full payload overwrite for existing point IDs rather than field-level patch semantics.

## Risks / Trade-offs

- [MinerU OpenAPI success responses are untyped] → Keep generated request models, but define manual response parsers and explicit failure handling in the Rust domain layer.
- [OCR and parsing can fail or be expensive] → Make the fallback chain explicit and allow metadata-only indexing when necessary.
- [Cached ZIP artifacts may consume significant disk space] → Treat them as cache data with deterministic keys and eventual cleanup policies.
- [State/data directory behavior differs by OS] → Make the directory selection target-aware and explicit in the contract.
- [Attachment metadata can change without attachment bytes changing] → Separate OCR cache invalidation from vector-metadata resync decisions in the SQLite ledger.
- [Too much runtime polymorphism could obscure persisted schema] → Restrict trait-based abstraction to runtime behavior seams and keep stored/shared data concrete.
- [Full metadata duplication increases storage usage] → Separate filterable indexed fields from preserved nested metadata.
- [Future OCR strategies may need richer outputs than raw Markdown] → Keep the trait design outcome-oriented so later implementations can add structure without breaking existing chunkers.

## Migration Plan

1. Replace the sidecar assumption with a Rust ingestion module and MinerU client integration.
2. Generate the MinerU request client from the OpenAPI and add domain-level response parsing.
3. Implement direct Markdown retrieval from MinerU and pass it through the new OCR/chunking abstractions.
4. Add local OCR artifact caching and SQLite indexing-state tracking.
5. Upsert chunks into Qdrant using the shared collection contract.
6. Add async MinerU task orchestration or alternative OCR strategies in later changes if needed.

Rollback is achieved by disabling indexing jobs without affecting the Rust MCP query or Zotero core contracts.

## Open Questions

- Which non-location chunk fields should be mandatory on every `Chunk` in phase 1 versus added once richer OCR outputs exist?
