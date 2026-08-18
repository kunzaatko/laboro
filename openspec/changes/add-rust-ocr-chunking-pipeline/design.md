## Context

The design direction has shifted from a Python indexing sidecar to a Rust-owned ingestion pipeline. Recent exploration showed three important things:

1. MinerU can be treated as an external HTTP service and can also be run locally as a Tokio-supervised `uvx` child process.
2. The local MinerU OpenAPI file is good enough to generate request-side Rust client scaffolding with Progenitor, but it leaves all success response bodies untyped (`schema: {}`), so response parsing must be wrapped manually.
3. MinerU structured outputs retain substantially more than Markdown: reading order, semantic block types, page indices, bounding boxes, captions, tables, figures, equations, and deep layout structure.
4. Local-source review shows that `content_list_v2` is a practical ordered, layout-aware mapping input, while ZIP bundles retain deeper artifacts such as `middle.json`, `model.json`, rendered Markdown, and derived files.

The result is a cohesive target architecture: Rust owns indexing orchestration; document-extraction providers remain integration boundaries; chunkers consume a provider-neutral rich semantic document; and Markdown is a deterministic retrieval rendering.

The intended Rust implementation shape is now more explicit: the application will be a single Rust binary that exposes separate `mcp` and `index` subcommands. Those subcommands will share internal service layers and contracts rather than calling one another through the MCP tool surface.

## Goals / Non-Goals

**Goals:**
- Define the Rust indexing pipeline and its responsibilities.
- Define the first MinerU integration slice around artifact retention and mapping `content_list_v2` into RichDocument.
- Capture source-priority rules for rich provider extraction, Zotero full-text, and metadata-only fallback.
- Define extensible document-extraction-provider, rich-document, chunking, and rendering abstractions that allow new providers later.
- Define managed `uvx` MinerU process supervision with external HTTP as an alternative runtime mode.
- Define where OCR artifacts and restart-safe indexing state live on disk.
- Define how cached OCR artifacts are keyed and invalidated.
- Ensure indexing output matches the shared semantic collection contract.

**Non-Goals:**
- Define the Rust semantic-query behavior in detail.
- Bind the architecture permanently to MinerU as the only document-extraction provider.
- Require a third-party plugin system.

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

### Decision: Treat document extraction as an external integration boundary
The system will call document-extraction providers over served APIs rather than embedding their implementation in Rust. MinerU is the first provider and is a document-extraction/understanding provider rather than merely an OCR engine.

Rationale:
- MinerU is already Python-native and exposes a service interface suitable for external orchestration.
- This preserves provider flexibility without forcing Python orchestration into the core application.

Alternatives considered:
- Flattening provider output to Markdown before chunking: rejected because it discards quality-critical structure.

### Decision: Support managed `uvx` and external HTTP MinerU runtime modes
The default local runtime mode SHALL use an async Tokio supervisor to launch a pinned `uvx` MinerU service process. It SHALL construct explicit argv, bind only to loopback, probe readiness, capture diagnostic output, use bounded restart behavior where configured, and kill and reap the child at indexing-session shutdown. An external HTTP endpoint remains an operational alternative.

Rationale:
- It removes Docker as a normal local requirement while retaining a narrow external process boundary.
- A warm process per indexing session avoids per-attachment startup overhead.
- The runtime mode remains outside the synchronous domain core.

Alternatives considered:
- Docker-required deployment: rejected as the default because it adds an avoidable operator dependency.
- One `uvx` process per attachment: rejected because repeated startup and environment resolution are inefficient.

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
- The indexing pipeline needs direct Zotero read capability access without
  routing through the MCP tool surface. It consumes the concrete contracts and
  capability methods curated by the prerequisite `zotero` bounded module; it
  does not depend on generated SDK types, raw clients, local/remote transport
  types, or client-routing internals.
- Shared service boundaries reduce drift between planning changes that all depend on the same data contracts.

Alternatives considered:
- Let internal components call MCP tools: rejected because it turns the public tool surface into an unnecessary internal RPC layer.
- Let indexing depend on generated Zotero SDK types or concrete clients:
  rejected because it would couple OCR/indexing work to transport implementation
  and bypass the prerequisite bounded Zotero module.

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

### Decision: Phase 1 maps MinerU rich structured output before chunking
The first implementation slice will retain the MinerU artifact bundle and map `content_list_v2` into a provider-neutral RichDocument. Chunking will consume RichDocument; Markdown will be derived by a deterministic renderer for retrieval and display.

Rationale:
- `content_list_v2` supplies an ordered, page-aware, bbox-bearing representation suitable for initial structure-aware chunking.
- The artifact bundle preserves `middle.json` and native files for debugging, remapping, and later advanced chunkers without leaking provider types into the domain core.

Alternatives considered:
- Markdown-first chunking: rejected because it creates a lossy and throwaway initial contract.

### Decision: Extraction transport abstraction supports sync and async MinerU flows
The extraction integration layer will support synchronous parse requests and asynchronous task-based requests, both normalizing to the same ExtractionResult and RichDocument domain contracts.

Rationale:
- The live service exposes both `/file_parse` and `/tasks/.../result` as meaningful transport modes.
- Async tasks are a natural fit for larger documents and artifact-oriented retrieval.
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

### Decision: Introduce rich document, rendering, and chunking abstractions from the start
The Rust indexing pipeline will define a provider-neutral RichDocument and lossless provider-native artifact bundle. It will preserve later extension paths without forcing other document-extraction providers to match MinerU-specific types.

Planned abstraction boundaries:
- An extraction integration layer that produces an `ExtractionResult` with artifact-bundle reference and extraction identity.
- A concrete `RichDocument` with ordered semantic nodes, hierarchy/relations, page anchors, and optional layout provenance.
- A `Chunker` runtime seam that synchronously accepts RichDocument and returns chunks with typed semantic locations.
- A `DocumentRenderer` runtime seam that synchronously derives Markdown, text, HTML, or structured views from RichDocument.
- Lossless `ProviderArtifactBundle` retention that preserves native files without embedding provider-specific types in RichDocument.

Rationale:
- The user wants later OCR strategies to be pluggable without reworking downstream chunking and indexing flows.
- Metadata propagation must happen at the chunk boundary, not as an afterthought.

Initial location model:
- deterministic semantic paths and ordered node references, page anchors, and available bounding boxes mapped from MinerU `content_list_v2`.

Future evolution:
- richer variants may add table-cell grids, confidence values, provider-specific subtypes, or deep-layout identifiers without changing the role of `Chunk` itself.

Alternatives considered:
- Hard-code MinerU Markdown straight into one indexing function: rejected because it loses structure and makes later provider substitutions costly.

### Decision: Cache provider-native artifacts and derive RichDocument and renderings
The system will treat the MinerU ZIP output as the canonical cached provider artifact bundle. RichDocument mapping and deterministic renderings are derived materializations.

Rationale:
- Native artifacts preserve complete information for remapping, debugging, and advanced provider-specific processing.
- RichDocument preserves portable semantic structure for all generic chunkers.
- Renderings remain independently versionable without changing chunk identities.

Implementation note:
- The ZIP is the canonical cached provider artifact.
- Materialized RichDocument and renderer outputs are derivable from that canonical artifact and do not need to be treated as primary artifact identities.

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

### Decision: Artifact cache keys include source bytes and extraction-processing identity
The artifact cache key will include attachment content identity together with provider kind, provider version, extraction options, and RichDocument mapper schema version.

Rationale:
- The same bytes may yield different extraction output under different providers or parsing options.
- Cache reuse remains correct across provider or mapper upgrades.
- This separates extraction cache invalidation from metadata-only resyncs.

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
- It records which source state and which extraction-processing identity a semantic record depends on.
- It is not the primary carrier of attachment bundle paths, chunk location, or full Zotero metadata.

Nested provenance shape:
- `content_provenance`: which Zotero item/attachment/version or equivalent source identity the record depends on
- `extraction_provenance`: which provider, provider processing identity, and mapper schema produced the RichDocument

Not part of provenance:
- artifact bundle references
- chunk location values
- the full Zotero metadata object already attached elsewhere on the chunk/payload

### Decision: Derive Qdrant point IDs deterministically from chunk identity
Chunk identity will be deterministic, and the Qdrant point ID will be derived from that chunk identity so upserts remain idempotent.

Rationale:
- Reindexing unchanged content should update existing points rather than create duplicates.
- Metadata-only updates can reuse the same point identities while refreshing payload fields.

Chunk identity basis:
- attachment-content identity
- extraction-processing and RichDocument mapping identities
- chunker identity, version, and configuration fingerprint
- deterministic semantic location based on node path/order, page anchors, and available bounding boxes

Renderer identity SHALL NOT alter chunk identity; it applies only to rendering-cache reuse.

### Decision: Treat metadata-only Zotero changes as payload-resync events
When Zotero metadata changes without invalidating attachment-content, extraction-processing, RichDocument mapping, or chunking identity, the system will refresh Qdrant payload metadata without rerunning extraction or changing chunk identities.

Rationale:
- This preserves expensive OCR work and stable semantic identities.
- It aligns the SQLite state ledger with the intended fallback and cache-invalidation rules.

Implementation note:
- The initial payload-resync mechanism will use a full payload overwrite for existing point IDs rather than field-level patch semantics.

## Risks / Trade-offs

- [MinerU OpenAPI success responses are untyped] → Keep generated request models, but define manual response parsers and explicit failure handling in the Rust domain layer.
- [Extraction and parsing can fail or be expensive] → Make the fallback chain explicit and allow metadata-only indexing when necessary.
- [Cached ZIP artifacts may consume significant disk space] → Treat them as cache data with deterministic keys and eventual cleanup policies.
- [State/data directory behavior differs by OS] → Make the directory selection target-aware and explicit in the contract.
- [Attachment metadata can change without attachment bytes changing] → Separate extraction cache invalidation from vector-metadata resync decisions in the SQLite ledger.
- [Too much runtime polymorphism could obscure persisted schema] → Restrict trait-based abstraction to runtime behavior seams and keep stored/shared data concrete.
- [Full metadata duplication increases storage usage] → Separate filterable indexed fields from preserved nested metadata.
- [Rich semantic model may be too broad] → Keep the portable core focused on pages, ordered semantic nodes, relations, and layout anchors; retain provider-native details losslessly in adjacent artifacts.
- [Managed process lifecycle may leak children] → Require readiness, bounded restart, explicit shutdown, kill-if-needed, and child reaping in the supervisor contract.

## Migration Plan

1. Replace the sidecar assumption with a Rust ingestion module and MinerU client integration.
2. Generate the MinerU request client from the OpenAPI and add domain-level response parsing.
3. Implement managed `uvx` MinerU supervision and external HTTP mode, then retain artifacts and map `content_list_v2` into RichDocument.
4. Add structure-aware chunking, deterministic renderers, local artifact caching, and SQLite indexing-state tracking.
5. Upsert chunks into Qdrant using the shared collection contract.
6. Add asynchronous MinerU task orchestration or alternative document-extraction providers in later changes if needed.

Rollback is achieved by disabling indexing jobs without affecting the Rust MCP query or Zotero core contracts.

## Open Questions

- Which portable semantic node kinds and relations are mandatory in the initial RichDocument mapper versus represented only through provider-native artifacts?
- What exact MinerU `uvx` command, readiness probe, and pinned package/version constitute the supported managed runtime contract?
