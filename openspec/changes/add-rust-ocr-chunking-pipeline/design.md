## Context

The design direction has shifted from a Python indexing sidecar to a Rust-owned ingestion pipeline. Recent exploration showed three important things:

1. MinerU can be invoked locally through its CLI by a `uvx` child process, producing a complete output tree for one source document.
2. MinerU's CLI owns any internal temporary service orchestration it needs; ZoteroMCP does not need a readiness probe, task polling loop, externally exposed endpoint, or OpenAPI contract to use that CLI.
3. MinerU structured outputs retain substantially more than Markdown: reading order, semantic block types, page indices, bounding boxes, captions, tables, figures, equations, and deep layout structure.
4. Local-source review shows that `content_list_v2` is a practical ordered, layout-aware mapping input, while ZIP bundles retain deeper artifacts such as `middle.json`, `model.json`, rendered Markdown, and derived files.

The result is a cohesive target architecture: Rust owns indexing orchestration; document-extraction providers remain integration boundaries; every provider owns its concrete document, chunker, provenance, and optional rendering model; and all provider output materializes into one stable indexing record.

The intended Rust implementation shape is now more explicit: the application will be a single Rust binary that exposes separate `mcp` and `index` subcommands. Those subcommands will share internal service layers and contracts rather than calling one another through the MCP tool surface.

All document indexing capabilities—target resolution, orchestration, SQLx state, embedding handoff, Qdrant ingestion integration, and semantic retrieval—will live under the `semantic` module. Delivery is a thin adapter only; implementation will remove root-level `indexer`, `ingest`, `storage`, and `retrieval` facades rather than retain parallel capability locations.

## Goals / Non-Goals

**Goals:**
- Define the Rust indexing pipeline and its responsibilities.
- Define the first MinerU integration slice around `uvx` CLI invocation, complete artifact retention, bundle-derived MinerUDocument construction, and MinerU-owned chunking.
- Capture explicit source-mode rules for rich provider extraction and text-only content.
- Define shared chunk/location/materialization/provenance contracts, provider-local chunker implementations, and provider-agnostic artifact-retention contracts that allow new providers later.
- Define one-shot local `uvx` MinerU CLI execution with caller-supplied supported CLI flags.
- Define where OCR artifacts and restart-safe indexing state live on disk.
- Define how cached OCR artifacts are keyed and invalidated.
- Ensure indexing output matches the shared semantic collection contract.

**Non-Goals:**
- Define the Rust semantic-query behavior in detail.
- Bind the architecture permanently to MinerU as the only document-extraction provider.
- Support a running MinerU server or a remote HTTP extraction backend in this change.
- Curate, validate, or normalize MinerU's general CLI option surface beyond arguments needed to protect application-owned input/output isolation.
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
The system will invoke document-extraction providers as external processes rather than embedding their implementation in Rust. MinerU is the first provider and is a document-extraction/understanding provider rather than merely an OCR engine.

Rationale:
- MinerU is Python-native and its supported CLI provides a simple process-completion and filesystem-output boundary.
- This preserves provider flexibility without forcing Python orchestration into the core application.

Alternatives considered:
- Flattening provider output to Markdown before chunking: rejected because it discards quality-critical structure.

### Decision: Invoke the pinned MinerU CLI through uvx for each extraction
The local extraction backend SHALL invoke a pinned MinerU package through `uvx`, selecting its `mineru` executable for each source document. The invocation owns a newly created private temporary workspace and supplies the source path and output path. It waits for the child process to complete and collects its output tree.

Rationale:
- It removes a global MinerU installation and application-owned server lifecycle while retaining a narrow external process boundary.
- `uvx` can cache its isolated environment while MinerU model/configuration persistence remains MinerU-owned.
- The process boundary remains async while parsing, provenance construction, and chunking remain synchronous.

Alternatives considered:
- Application-managed `uvx` server: rejected because readiness, restart, polling, and server lifecycle are unnecessary application complexity for local CLI use.
- External HTTP endpoint: deferred; a future backend may implement the same extraction contract.

### Decision: Keep MinerU arguments and deadlines in the selected extractor configuration
The user-facing indexing configuration selects an extractor profile. That profile owns ordered literal MinerU argument tokens and an optional deadline; neither is supplied per extraction request. The backend passes the selected tokens directly to `mineru`, without a shell. ZoteroMCP owns and supplies the source input and temporary output arguments and rejects profile tokens that attempt to override `-p`/`--path`, `-o`/`--output`, or select `--api-url`.

Rationale:
- It makes each job reproducible: the selected extractor profile is visible in dry-run output and supplies the effective processing identity used for cache reuse.
- Application-owned paths preserve single-input isolation and ensure the extractor controls where output is collected.

Alternatives considered:
- A curated typed flag model: rejected because it would duplicate a rapidly evolving MinerU CLI surface and prevent callers from using supported flags directly.
- Fully caller-owned argv: rejected because it would allow callers to redirect input/output or bypass the local-CLI boundary.

### Decision: Extraction backends return bundles; providers derive documents from bundles
`ExtractionBackend` is the runtime behavior seam for extraction. It accepts a source input and extraction request and returns a non-generic `ExtractionResult` containing an extraction identity and a lossless provider artifact bundle. It does not return a parsed provider document.

MinerU-local code parses `content_list_v2` from `MineruArtifactBundle` into `MineruDocument` after extraction or cache rehydration. The existing MinerU-native chunker continues to consume `MineruDocument` directly. No generic document-parser trait is introduced: bundle-to-document parsing is provider-local concrete behavior, while backend selection remains the only runtime seam.

Rationale:
- The complete bundle is the durable extraction result and can be cached and reprocessed without rerunning MinerU.
- It separates external extraction from synchronous provider-native document parsing and chunking.
- It leaves a future local/remote backend able to return the same bundle-first result without changing downstream provider logic.

Alternatives considered:
- Return a document and bundle from the backend: rejected because it makes the transient extraction call, rather than the retained bundle, the source of the provider document.
- Introduce a generic bundle-to-document trait: rejected because provider parsing is a concrete provider responsibility, not a currently required polymorphic seam.

### Decision: Retain the complete regular-file output tree as a bundle
After successful CLI completion, the MinerU backend retains every regular file written below its private output root under a stable relative artifact name. A supported profile must yield one canonical Markdown artifact and one supported `content_list_v2` artifact; output discovery rejects missing or ambiguous required artifacts. The system relies on the private workspace and supported MinerU output contract and does not perform symlink-specific validation.

Rationale:
- Retaining all outputs preserves future MinerU artifacts without an application-maintained allowlist.
- Required files make provider-document parsing and canonical text availability testable.

Alternatives considered:
- Retain only known file names: rejected because it silently discards useful provider output and creates an upgrade-maintenance burden.
- Retain Markdown only: rejected because it prevents structure-aware document rehydration and chunking.

### Decision: Make execution deadlines opt-in and preserve cancellation cleanup
The selected extractor profile carries `Option<Duration>` for an execution deadline, with `None` as the default. Without a deadline, the backend waits for MinerU completion. On explicit cancellation or configured timeout, the backend terminates and reaps the launched child. V1 does not retain private workspaces after completion or failure; bounded process diagnostics are returned in the structured failure only.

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

### Decision: Phase 1 derives MinerUDocument from the retained output bundle before provider-owned chunking
The first implementation slice will construct MinerUDocument from the retained bundle's supported `content_list_v2` artifact and invoke the MinerU-owned native chunker directly. Markdown is a required retained artifact; `middle.json`, model output, images, and other CLI artifacts are retained raw unless and until a reviewed parser contract needs them.

Rationale:
- `content_list_v2` supplies an ordered, page-aware, bbox-bearing representation suitable for initial structure-aware chunking.
- The complete artifact bundle preserves native files for debugging, remapping, and later advanced chunkers without leaking provider types into the domain core.

Alternatives considered:
- Markdown-first chunking: rejected because it creates a lossy and throwaway initial contract.

### Decision: Use traits selectively at runtime seams and concrete types for shared data contracts
The Rust architecture will use trait-based abstractions for extraction backends, state-store adapters, embedding/vector adapters when introduced, shared chunk contracts, and provider artifact retention/retrieval. It will use concrete shared structs and enums for persisted or serialized contracts such as IndexChunk, provenance, SQLite records, job plans, and Qdrant payloads.

Rationale:
- External research indicates that pervasive trait-object use is a poor fit for schema-bearing data and persistence boundaries.
- Concrete data contracts are easier to serialize, migrate, debug, and share across SQLite, Qdrant, and MCP-facing layers.
- Trait-based seams remain useful where runtime behavior selection is genuinely needed.

Alternatives considered:
- Use trait objects broadly for most cross-layer contracts: rejected because it hides schema, complicates serialization, and increases object-safety friction.

### Decision: Place the complete semantic capability bundle under one root module
The root library SHALL expose one private `semantic` module for semantic indexing and retrieval functionality. It SHALL own shared document contracts, `extraction`, `chunking`, artifact cache/storage, indexing-state storage, retrieval/vector contracts, and indexing orchestration. MinerU SHALL be implemented below `semantic::extraction::mineru`; generic modules SHALL not depend on MinerU types. This is a deliberate V1 cohesion choice; later restructuring into narrower internal modules or crates is deferred until stable capability interaction contracts justify it.

### Decision: Providers own document, chunker, rendering, and typed document provenance models
The Rust indexing pipeline will not introduce a shared provider-neutral Document in V1. Each ContentProvider owns its concrete document/content type, chunker, optional rendering model, and typed provider provenance; shared contracts exist only where all providers must converge before persistence and retrieval.

Planned abstraction boundaries:
- An extraction integration layer that produces an `ExtractionResult` with artifact-bundle reference and extraction identity.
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
- This keeps extraction cache reuse scoped to attachment content and extraction processing.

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

Chunk identity basis:
- attachment-content identity
- extraction-processing and provider-document identities
- chunker identity, version, and configuration fingerprint
- deterministic canonical location based on ordered text, plus optional node/page/bbox enrichment

Renderer identity SHALL NOT alter chunk identity; it applies only to rendering-cache reuse.

### Decision: Treat Zotero metadata changes as payload-synchronization events
When Zotero metadata or its indexed version changes while attachment content, extraction processing, provider document, and chunking identities remain unchanged, `index sync` plans a payload metadata refresh for the existing deterministic point IDs. It SHALL NOT rerun extraction, provider-document construction, chunking, or embedding, and it SHALL preserve all named embedding vectors.

The initial Qdrant operation may overwrite the complete shared payload for each affected point rather than use field-level patches. The orchestrator commits the corresponding metadata/version state only after Qdrant ingestion returns confirmed payload-refresh operations.

### Decision: User-selected indexing configuration selects one compatible source mode and capability profile
The indexing capability receives one explicit configuration describing exactly one selected source mode, the selected extractor profile when needed by that mode, and its compatible provider-owned chunking profile. This configuration is an input to planning and execution, not a second independently resolved source-selector subsystem.

The orchestrator does not infer source quality or select fallbacks. If the selected mode cannot produce valid content for a target, it returns a structured failure to delivery. The user or developer decides whether to correct the selected configuration, source, or provider behavior.

Rationale:
- The user can see and reproduce the exact source and capability configuration used by a job.
- A provider may expose supported chunking profiles without permitting arbitrary cross-provider chunker combinations.
- A source-mode fallback chain: rejected because it imposes an unrequested quality ordering and can hide source/provider failures.

Alternatives considered:
- Separate SourceSelector runtime seam: rejected because it duplicates orchestration policy without adding a substitution need.
- Globally configurable provider/chunker matrix: rejected because it permits unsupported combinations and weakens provider ownership.

### Decision: Parent orchestration owns Zotero metadata and content provenance
Target resolution and orchestration own the Zotero item, attachment, source-version, source-tier, and full metadata inputs. They construct `ContentProvenance` and pass it into the selected provider pipeline. A provider owns only extraction facts and its typed provider-local document provenance. Materialization combines those values into the canonical persisted provenance; providers do not query or reinterpret Zotero transport, item metadata, or source-tier policy.

### Decision: Semantic orchestration plans before mutation; delivery owns dry-run output
Every `index extract`, `index add`, and `index sync` invocation first resolves targets and produces a concrete job plan from the selected configuration, current Zotero domain values, durable ledger records, and local artifact cache. Semantic orchestration exposes this deterministic plan to delivery and execution. The delivery layer owns `--dry-run` command handling and renders the plan without extraction, cache writes, ledger writes, embedding requests, vector writes, or external vector-database calls.

For `extract`, the plan lists each resolved source path, file size, selected source mode and extractor profile, and whether extraction/cache persistence is required. For `add`, it classifies each target as extraction plus later chunk materialization, chunk rematerialization from an existing bundle, unchanged, or unavailable for the selected mode. When a reusable bundle is locally available, planning derives the provider document and chunks in memory and reports chunk count; it never calls an embedding service. Embedding request counts, text lengths, and Qdrant/database profile reporting are owned by the later `add-qdrant-semantic-ingestion-retrieval` capability.

### Decision: Extraction and indexing state are explicit orchestrator-owned stages
The orchestrator owns the allowed lifecycle states and transitions. A successful `index extract` persists a validated artifact bundle and records extraction-stage state, but does not chunk, embed, or vector-upsert. `index add` may reuse that state to chunk and plan/perform later ingestion. Ledger state is advanced only after the corresponding stage succeeds; vector-sync completion is committed only after an idempotent vector write succeeds. A retry after an uncertain vector-write outcome repeats deterministic upserts rather than treating Qdrant as the state authority.

Only rich extraction provider tiers participate in artifact-bundle retention in V1. Zotero full text is recreated from the currently resolved curated Zotero domain values, records source-tier/content provenance, and never requires a provider artifact-bundle route.

For a vector-synchronized target, the ledger retains a manifest identity and enumerable prior deterministic point IDs paired with their embedding-profile vector names. The manifest identity detects a membership change cheaply; the retained members identify obsolete profile vectors when rechunking produces a smaller or otherwise changed set. A hash alone cannot safely support stale-point removal. The later Qdrant capability may delete a whole point only once the ledger establishes that no embedding-profile vector memberships remain.

The orchestrator is the sole ledger operator. It produces a `VectorSyncPlan` containing materialized desired chunks, the selected embedding profile, and prior point/profile memberships; Qdrant ingestion applies that plan and returns confirmed operations. Only the orchestrator commits the resulting ledger transition. The Qdrant capability never reads or writes SQLx state directly.

### Decision: Use SQLx for the durable indexing-state adapter
The first durable indexing-state adapter SHALL use SQLx with SQLite. The state-store port remains a small synchronous-domain conversation expressed in concrete records and deterministic transition results; the SQLx adapter performs its database I/O at the integration boundary and owns migrations/transactions. The implementation must not hold a database transaction or borrow across unrelated external awaits.

Rationale:
- SQLx provides checked query support, migrations, and async SQLite access compatible with the established external-I/O boundary.
- A state-store port preserves focused in-memory test doubles without abstracting every semantic component.

Alternatives considered:
- Continue with rusqlite: rejected for this capability because its synchronous access would require additional blocking isolation in the async orchestration path.

### Decision: Defer embedding and vector schema contracts to Qdrant semantic ingestion and retrieval
This change does not establish embedding-model, multivector, hybrid-search, reranking, Qdrant collection, or vector-write contracts. It stops at deterministic target resolution, extraction, document construction, chunk materialization, and state planning. `add-qdrant-semantic-ingestion-retrieval` owns embedding/Qdrant planning and execution, including any cost reporting based on materialized chunks. Indexing and retrieval must ultimately use one shared Qdrant client, configuration source, and collection-schema contract.

## Risks / Trade-offs

- [MinerU CLI output layout or supported flags can change across releases] → Pin the package version, include its version and effective arguments in extraction identity, and validate required output artifacts for the supported profile.
- [MinerU CLI can run for a long time] → Default to no deadline, expose an opt-in timeout, and kill/reap only for explicit cancellation or configured timeout.
- [Extraction and parsing can fail or be expensive] → Require an explicit source mode and return its failures without applying an inferred fallback.
- [Cached ZIP artifacts may consume significant disk space] → Treat them as cache data with deterministic keys and eventual cleanup policies.
- [State/data directory behavior differs by OS] → Make the directory selection target-aware and explicit in the contract.
- [Too much runtime polymorphism could obscure persisted schema] → Restrict trait-based abstraction to runtime behavior seams and keep stored/shared data concrete.
- [Full metadata duplication increases storage usage] → Separate filterable indexed fields from preserved nested metadata.
- [Provider metadata may drift or become oversized] → Materialize specialized chunks into IndexChunk through a schema-versioned, namespaced JSON-object map with reserved-key, shape, size, and nesting validation.
- [Generic provenance cannot deserialize unknown provider types] → Use generic `ChunkProvenance<T>` only inside statically typed provider paths and a concrete explicitly tagged provider-provenance union at all durable boundaries.
- [Mixed provider metadata needs filtering] → Preserve valid metadata in Qdrant and create payload indexes for configured provider/chunker metadata paths so a broad search can be refined by a follow-up metadata-filtered search.
- [CLI process lifecycle may leak children after cancellation] → Explicitly kill and reap a launched child when cancelled or when an opt-in timeout expires.
- [Dry-run drifts from execution] → Build both dry-run and execution from the same immutable resolved job plan; dry-run suppresses side effects rather than using a separate selection path.
- [Extraction success is mistaken for indexed success] → Persist explicit orchestrator-owned stage completion and report extraction-only state separately from chunk/vector synchronization.
- [SQLx migration or transaction failure leaves partial state] → Apply versioned migrations before stateful work and commit each completed stage atomically after its durable side effect succeeds.
- [The example corpus may omit a valid MinerU element type or optional field] → Treat the committed corpus as the supported contract, validate every corpus example during generation, and require an intentional corpus/schema update when new provider output is accepted.
- [A failed composition patch could produce partial or invalid generated input] → Use `json_patch::patch` on an owned schema value, propagate its error before code generation, and test a failing patch leaves the source value unchanged.
- [Generated per-type schemas can drift from the base schema or be nondeterministic] → Sort discovered type values, generate valid JSON arrays rather than JSONL, canonicalize outputs, and verify regeneration is byte-stable.

## Migration Plan

1. Replace the sidecar assumption with a Rust semantic capability bundle and bundle-first MinerU CLI extraction integration.
2. Implement the semantic extraction contracts, `uvx` CLI execution, complete output-tree retention, generated MinerU types, and bundle-derived MinerUDocument construction.
3. Add provider-owned text-only and MinerU-native chunking, IndexChunk materialization, local artifact caching, SQLx indexing-state tracking, and extract/add/sync planning.
4. Define and implement the shared embedding/vector and Qdrant collection contract in a later planning phase before enabling vector writes.
5. Add a remote MinerU or alternative document-extraction backend in a later change if needed.

Rollback is achieved by disabling indexing jobs without affecting the Rust MCP query or Zotero core contracts.

## Open Questions

- Which provider/chunker metadata paths should receive Qdrant indexes by default versus be enabled explicitly by configuration?
