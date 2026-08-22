## Context

The design direction has shifted from a Python indexing sidecar to a Rust-owned ingestion pipeline. Recent exploration showed three important things:

1. MinerU can be treated as an external HTTP service and can also be run locally as a Tokio-supervised `uvx` child process.
2. The local MinerU OpenAPI describes only four useful endpoints and leaves all success response bodies untyped (`schema: {}`), so a small manual provider-local HTTP client is clearer and safer than generated client scaffolding.
3. MinerU structured outputs retain substantially more than Markdown: reading order, semantic block types, page indices, bounding boxes, captions, tables, figures, equations, and deep layout structure.
4. Local-source review shows that `content_list_v2` is a practical ordered, layout-aware mapping input, while ZIP bundles retain deeper artifacts such as `middle.json`, `model.json`, rendered Markdown, and derived files.

The result is a cohesive target architecture: Rust owns indexing orchestration; document-extraction providers remain integration boundaries; every provider owns its concrete document, chunker, provenance, and optional rendering model; and all provider output materializes into one stable indexing record.

The intended Rust implementation shape is now more explicit: the application will be a single Rust binary that exposes separate `mcp` and `index` subcommands. Those subcommands will share internal service layers and contracts rather than calling one another through the MCP tool surface.

## Goals / Non-Goals

**Goals:**
- Define the Rust indexing pipeline and its responsibilities.
- Define the first MinerU integration slice around Typify-generated output types, artifact retention, MinerUDocument construction, and MinerU-owned chunking.
- Capture source-priority rules for rich provider extraction, text-only content, and metadata-only fallback.
- Define shared chunk/location/materialization/provenance contracts, provider-local chunker implementations, and provider-agnostic artifact-retention contracts that allow new providers later.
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

### Decision: Implement a bounded manual MinerU HTTP client
The MinerU client will be a provider-local manual client for exactly `POST /file_parse`, `POST /tasks`, `GET /tasks/{task_id}`, and `GET /tasks/{task_id}/result`. It will use the shared HTTP execution facilities and explicitly validate response envelopes before handing artifacts to the MinerU document parser.

Rationale:
- The OpenAPI exposes only a small endpoint surface and leaves successful responses as generic objects.
- Explicit request construction and response validation keep the provider boundary understandable and avoid code generation for incomplete contracts.

Alternatives considered:
- Progenitor-generated client: rejected because its request-generation benefit does not outweigh opaque success-response handling for four endpoints.

### Decision: Generate MinerU output types with Typify
The MinerU submodule will use Typify in `build.rs` to generate private Rust types from version-controlled JSON Schemas for supported `content_list_v2` and `middle.json` output structures. The build SHALL write generated code to `OUT_DIR`, include it privately from `semantic::extraction::mineru`, and rerun when any consumed schema artifact changes.

Rationale:
- The MinerU output schemas are large and structured: `content_list_v2` includes typed elements, content, bbox, and subtype fields, while `middle.json` includes backend metadata and page/block/line/span structures.
- Typify generation keeps the MinerU-native document contract tied to reviewed schemas without manually duplicating that detail.

### Decision: Derive the `content_list_v2` schema from examples and compose its element union before Typify
Developer-local MinerU `content_list_v2` output examples are the evidence source for schema regeneration; the example corpus itself is NOT version-controlled (it lives in git-ignored working output such as `MinerU/test-pdfs-out/`). A dedicated deterministic developer workflow SHALL:

1. run the existing quicktype JSON-to-schema behavior over the complete local example corpus to regenerate the base output schema;
2. use `jq` to enumerate the sorted distinct top-level `MineruElement.type` values and to materialize a valid JSON array of matching blocks for each value;
3. run the same quicktype behavior independently for every filtered block array, producing one schema artifact per observed element type; and
4. retain ONLY the regenerated base ("global") schema and the per-type ("content part") schema artifacts under version control for review — the source examples are not committed.

The actual discriminator is the top-level `MineruElement.type`; the observed `content` objects do not contain a `type` property. During `build.rs` generation, the project SHALL load the base schema and all per-type schemas, construct an RFC 6902 patch dynamically from those artifacts, and apply it using the Rust `json-patch` crate before passing the composed schema to Typify. The patch SHALL replace the base `MineruElement` definition with a `oneOf` whose variants retain common element fields and reference a type-specific content schema. Every variant SHALL require `type` and constrain it with a single-value string `enum`, which is compatible with the draft-06 source schema and Typify 0.7's internally tagged-enum recognition.

The composed schema is an in-memory build artifact. The committed base and per-type schemas remain the reviewable products of the deterministic example-generation workflow; source examples stay developer-local.

Rationale:
- Generic sample-to-schema inference merges different object shapes and therefore loses the semantic partition represented by `MineruElement.type`.
- Per-type inference derives content-field allocation from the corpus rather than requiring handwritten Rust types or a manually maintained field map.
- Keeping the RFC 6902 assembly in Rust avoids a Python build-time dependency and applies the established patch standard atomically to an owned `serde_json::Value`.
- Keeping generated schema inputs version-controlled makes provider-contract changes reviewable while keeping the bulky source examples git-ignored (the build depends only on the reviewed schema artifacts, not on untracked local examples).

Alternatives considered:
- Replace quicktype with another sample-to-schema generator: rejected because no established generator reliably infers discriminated object unions from mixed JSON examples without an explicit discriminator rule.
- Hand-author a `oneOf` patch with every variant field: rejected because it duplicates field allocation already present in the examples and would drift as MinerU output changes.
- Generate Rust enums directly from handwritten types: rejected because the required source-of-truth direction is examples → schema → Rust types.

### Decision: Use shared internal services beneath CLI and MCP adapters
The Rust implementation will define shared internal service layers for Zotero access, extraction orchestration, indexing state, and semantic retrieval. The CLI subcommands and MCP tool handlers will act as thin adapters over those services.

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

### Decision: Phase 1 constructs MinerUDocument before provider-owned chunking
The first implementation slice will retain the MinerU artifact bundle, construct MinerUDocument from Typify-generated types for `content_list_v2` and `middle.json`, and invoke the MinerU-owned native chunker directly. Markdown and other views are optional deterministic provider-owned renderings for retrieval and display.

Rationale:
- `content_list_v2` supplies an ordered, page-aware, bbox-bearing representation suitable for initial structure-aware chunking.
- The artifact bundle preserves `middle.json` and native files for debugging, remapping, and later advanced chunkers without leaking provider types into the domain core.

Alternatives considered:
- Markdown-first chunking: rejected because it creates a lossy and throwaway initial contract.

### Decision: Extraction transport abstraction supports sync and async MinerU flows
The extraction integration layer will support synchronous parse requests and asynchronous task-based requests, both normalizing to the same ExtractionResult and concrete provider-document domain contracts.

Rationale:
- The live service exposes both `/file_parse` and `/tasks/.../result` as meaningful transport modes.
- Async tasks are a natural fit for larger documents and artifact-oriented retrieval.
- Supporting both at the abstraction boundary avoids coupling future cache and retry behavior to only one transport style.

Alternatives considered:
- Sync-only abstraction: rejected because it would make later ZIP-oriented or long-running OCR flows awkward.

### Decision: Use traits selectively at runtime seams and concrete types for shared data contracts
The Rust architecture will use trait-based abstractions for ContentProviders, shared chunk contracts, and provider artifact retention/retrieval. It will use concrete shared structs and enums for persisted or serialized contracts such as Document, IndexChunk, provenance, SQLite records, and Qdrant payloads.

Rationale:
- External research indicates that pervasive trait-object use is a poor fit for schema-bearing data and persistence boundaries.
- Concrete data contracts are easier to serialize, migrate, debug, and share across SQLite, Qdrant, and MCP-facing layers.
- Trait-based seams remain useful where runtime behavior selection is genuinely needed.

Alternatives considered:
- Use trait objects broadly for most cross-layer contracts: rejected because it hides schema, complicates serialization, and increases object-safety friction.

### Decision: Place semantic functionality under one root module
The root library SHALL expose one private `semantic` module for semantic indexing and retrieval functionality. It SHALL own shared document contracts, `extraction`, `chunking`, `storage`, `retrieval`, and `indexer` concerns. MinerU SHALL be implemented below `semantic::extraction::mineru`; generic modules SHALL not depend on MinerU types.

### Decision: Providers own document, chunker, rendering, and typed provenance models
The Rust indexing pipeline will not introduce a shared provider-neutral Document in V1. Each ContentProvider owns its concrete document/content type, chunker, optional rendering model, and typed provider provenance; shared contracts exist only where all providers must converge before persistence and retrieval.

Planned abstraction boundaries:
- An extraction integration layer that produces an `ExtractionResult` with artifact-bundle reference, extraction identity, and a concrete provider document.
- Concrete provider documents such as MinerUDocument, including a text-only provider document for Zotero full text, each with provider-owned deterministic chunking and optional renderers.
- Shared `Chunker<Input, Output>` and specialized-chunk contracts in one semantic chunk-contract module; provider-specific implementations live inside their ContentProvider submodule.
- A validated materialization boundary from specialized chunk output to owned canonical IndexChunk.
- Provider-owned deterministic renderers or views that do not affect chunk identity.
- Shared retention/retrieval traits owned by semantic storage; provider-specific artifact-bundle implementations live inside their ContentProvider submodule. Storage uses trait-bounded helpers and enum dispatch without deserializing provider-native types.

Rationale:
- The user wants later OCR strategies to be pluggable without requiring a lossy common projection or a global provider/chunker compatibility matrix.
- Metadata propagation must happen at the chunk boundary, not as an afterthought.

Initial location model:
- deterministic ordered-text ordinal and range values for every chunk.
- optional semantic paths, node references, page anchors, and bounding boxes when a ContentProvider supplies them.

Future evolution:
- richer variants may add table-cell grids, confidence values, provider-specific subtypes, or deep-layout identifiers without changing the role of `Chunk` itself.

Alternatives considered:
- Hard-code MinerU Markdown straight into one indexing function: rejected because it loses structure and makes later provider substitutions costly.

### Decision: Cache provider-native artifacts and derive provider-owned documents and renderings
The system will treat the MinerU ZIP output as the canonical cached provider artifact bundle. Concrete provider-document parsing and deterministic provider-owned renderings are derived materializations.

Rationale:
- Native artifacts preserve complete information for remapping, debugging, and advanced provider-specific processing.
- Renderings remain independently versionable without changing chunk identities.

Implementation note:
- The ZIP is the canonical cached provider artifact.
- Materialized provider documents and renderer outputs are derivable from that canonical artifact and do not need to be treated as primary artifact identities.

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
The artifact cache key will include attachment content identity together with provider kind, provider version, extraction options, and provider-document parser schema version.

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
- `extraction_provenance`: which provider, provider processing identity, and parser schema produced the provider document
- `provider_provenance`: provider-specific facts represented as a typed local value during provider processing and as an explicit tagged union variant at the persistence boundary

Provider-local provenance SHALL use `ChunkProvenance<T>` where `T: ProviderProvenance`. `ProviderProvenance` supplies the common provider-independent operations and serialization requirements. This generic composition is limited to statically typed provider paths. Before SQLite, Qdrant, or retrieval consumes a chunk, the provider converts its `T` into the one concrete tagged persisted union. The persisted union is deliberately closed for built-in providers; adding a provider requires an explicit new variant and serialization tests.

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
- extraction-processing and provider-document identities
- chunker identity, version, and configuration fingerprint
- deterministic canonical location based on ordered text, plus optional node/page/bbox enrichment

Renderer identity SHALL NOT alter chunk identity; it applies only to rendering-cache reuse.

### Decision: Treat metadata-only Zotero changes as payload-resync events
When Zotero metadata changes without invalidating attachment-content, extraction-processing, provider-document, or chunking identity, the system will refresh Qdrant payload metadata without rerunning extraction or changing chunk identities.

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
- [Provider metadata may drift or become oversized] → Materialize specialized chunks into IndexChunk through a schema-versioned, namespaced JSON-object map with reserved-key, shape, size, and nesting validation.
- [Generic provenance cannot deserialize unknown provider types] → Use generic `ChunkProvenance<T>` only inside statically typed provider paths and a concrete explicitly tagged provider-provenance union at all durable boundaries.
- [Mixed provider metadata needs filtering] → Preserve valid metadata in Qdrant and create payload indexes for configured provider/chunker metadata paths so a broad search can be refined by a follow-up metadata-filtered search.
- [Managed process lifecycle may leak children] → Require readiness, bounded restart, explicit shutdown, kill-if-needed, and child reaping in the supervisor contract.
- [The example corpus may omit a valid MinerU element type or optional field] → Treat the committed corpus as the supported contract, validate every corpus example during generation, and require an intentional corpus/schema update when new provider output is accepted.
- [A failed composition patch could produce partial or invalid generated input] → Use `json_patch::patch` on an owned schema value, propagate its error before code generation, and test a failing patch leaves the source value unchanged.
- [Generated per-type schemas can drift from the base schema or be nondeterministic] → Sort discovered type values, generate valid JSON arrays rather than JSONL, canonicalize outputs, and verify regeneration is byte-stable.

## Migration Plan

1. Replace the sidecar assumption with a Rust ingestion module and MinerU client integration.
2. Generate the MinerU request client from the OpenAPI and add domain-level response parsing.
3. Implement the semantic module contracts, managed `uvx` MinerU supervision and external HTTP mode, generated MinerU types, and MinerUDocument construction.
4. Add provider-owned text-only and MinerU-native chunking, IndexChunk materialization, deterministic provider renderers, local artifact caching, and SQLite indexing-state tracking.
5. Upsert chunks into Qdrant using the shared collection contract.
6. Add asynchronous MinerU task orchestration or alternative document-extraction providers in later changes if needed.

Rollback is achieved by disabling indexing jobs without affecting the Rust MCP query or Zotero core contracts.

## Open Questions

- Which MinerU `content_list_v2` and `middle.json` schema versions and fields are supported by the initial generated/maintained Rust types?
- Which provider/chunker metadata paths should receive Qdrant indexes by default versus be enabled explicitly by configuration?
- What exact MinerU `uvx` command, readiness probe, and pinned package/version constitute the supported managed runtime contract?
