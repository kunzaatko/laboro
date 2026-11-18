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
- Capture explicit provider-profile selection without inferred fallback behavior.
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

### Decision: Centralize configuration loading and inject typed namespaces

One `pub(crate)` application configuration capability owns config-path discovery, built-in/platform defaults, TOML parsing, documented environment overrides, CLI overrides, strict root composition, validator invocation, cross-namespace resolution, and secret resolution. Capability modules own their concrete namespaced configuration structs and namespace-local validation but receive typed raw/resolved values; they do not read TOML, configuration environment variables, or Clap arguments themselves. This change owns loader policy plus Zotero/provider/storage namespaces; `add-qdrant-semantic-ingestion-retrieval` owns embedding, Qdrant, collection, and retrieval namespace types.

V1 uses hand-written loading with Serde plus pinned `toml` 1.1 rather than config-rs, Figment, or Confique. The source policy is small and auditable, while project-specific profile/reference validation would remain application-owned under any framework. Resolved secret values use pinned `secrecy` 0.10. Configuration is loaded once at startup and is immutable for the process lifetime.

Precedence from lowest to highest is built-in defaults, `ProjectDirs` platform paths, optional default TOML, documented allowlisted environment overrides, and explicit CLI overrides. A missing platform-default TOML is valid; an explicitly requested missing file is an error. Unknown fields are rejected recursively. Names are case-sensitive. Unused valid profiles are allowed.

The existing `ZOTERO_*` names are ordinary supported inputs, not a compatibility branch: Zotero URL/library variables are documented environment overrides, and `ZOTERO_API_KEY` is the default secret reference. `ZoteroConfig::from_env` is removed once the centralized loader is wired; MCP, index commands, and test helpers use typed loader output or explicit test structs.

Commands validate the complete typed configuration and all references but resolve secrets and construct runtime capabilities only when required. Extraction and all dry-runs remain free of embedding/Qdrant secret resolution, FastEmbed initialization, and Qdrant/network side effects. Add execution constructs the selected collection's dependencies. Sync opens the ledger before deciding whether absent semantic configuration is `no_work` or an unresolved tracked-scope error. MCP always constructs Zotero delivery and registers semantic search only when complete semantic configuration exists, while deferring backend connection/model initialization until use where practical.

Rationale:
- One loader makes source precedence and redaction testable and prevents capability-specific configuration drift.
- Typed namespaces preserve module ownership without passing an untyped global map.
- Separate raw, validated, resolved, and runtime-construction phases keep operational failures out of TOML parsing.

Rejected alternatives:
- Independent per-capability loaders: duplicates precedence and environment policy and prevents cross-reference validation.
- A global mutable settings singleton: obscures dependencies and complicates tests.
- A configuration framework in V1: unnecessary for one TOML file and a narrow environment allowlist.
- Hot reload: undefined for in-flight indexing, SQLx, embedding models, and Qdrant clients.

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
The local extraction backend SHALL invoke exact package coordinate `mineru[all]==3.4.5` through `uvx --from 'mineru[all]==3.4.5' mineru` for each source document. The canonical coordinate string participates unchanged in extraction-processing identity and cache keys. The invocation owns a newly created private temporary workspace, supplies the source/output paths, waits for the child process, and collects its output tree.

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
After successful CLI completion, the MinerU backend retains every regular file written below its private output root under a stable relative artifact name. A supported profile must yield one canonical Markdown artifact and one supported `content_list_v2` artifact; output discovery rejects missing or ambiguous required artifacts. Output-tree collection validates every entry, accepts regular files only, and rejects symbolic links without following them.

Rationale:
- Retaining all outputs preserves future MinerU artifacts without an application-maintained allowlist.
- Required files make provider-document parsing and canonical text availability testable.

Alternatives considered:
- Retain only known file names: rejected because it silently discards useful provider output and creates an upgrade-maintenance burden.
- Retain Markdown only: rejected because it prevents structure-aware document rehydration and chunking.

### Decision: Make execution deadlines opt-in and preserve cancellation cleanup
The selected extractor profile carries `Option<Duration>` for an execution deadline, with `None` as the default. Without a deadline, the backend waits for MinerU completion. On explicit cancellation or configured timeout, the backend terminates and reaps the launched child. V1 does not retain private workspaces after completion or failure; bounded process diagnostics are returned in the structured failure only.

### Decision: Generate the consumed MinerU document types with Typify
The MinerU submodule will use Typify in `build.rs` to generate private Rust types from version-controlled JSON Schemas for the consumed `content_list_v2` structure. The build SHALL write generated code to `OUT_DIR`, include it privately from `semantic::extraction::mineru`, and rerun when any consumed schema artifact changes. Other MinerU files, including `middle.json`, remain retained opaque artifacts until a later reviewed parser requires generated types for them.

Rationale:
- The consumed `content_list_v2` schema is large and structured, with typed elements, content, bbox, and subtype fields.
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

### Decision: The `index` concern exposes `extract`, `add`, and `sync` workflows with explicit scopes
The first indexing CLI surface distinguishes extraction-only work, explicit collection-scoped indexing, and synchronization of ledger-tracked content.

Initial commands:
- `index extract` for extraction/cache work only
- `index add [--into <configured-qdrant-collection>]` for explicit indexing/upsert requests, defaulting to the configured default Qdrant collection
- `index sync [--into <configured-qdrant-collection>]` for synchronization of one configured collection's ledger subset, defaulting to the configured default Qdrant collection

Initial selectors:
- repeatable `--collection <name>` and `--item <title-or-key>` plus optional `--all` form a set union on `extract` and `add`; at least one selector is required
- the same optional union selectors restrict `sync`; no selectors means all tracked targets in its selected/default Qdrant collection
- each `--collection` resolves one unique collection name, recursively traverses descendants, and deduplicates parent items and attachments across all selector clauses

Default behavior:
- `index add` and `index sync` use the configured default Qdrant collection when `--into` is omitted
- unscoped `index sync` syncs every target represented in the selected/default collection's ledger subset, including vector/provider-version staleness
- a valid selector with no compatible PDF attachments returns a successful no-work plan with a brief warning

These are eventual workflow semantics, not a claim that Phase 5 implements real add/sync ingestion. The approved Phase-5 execution boundary below governs delivery until later Qdrant phases enable that runtime.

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

### Decision: Use traits selectively at behavior seams and concrete orchestration contracts
The Rust architecture will use trait-based abstractions for extraction backends, state-store adapters, payload-part providers, shared chunk contracts, and provider artifact retention/retrieval. It will use concrete shared structs and enums for SQLite records, job plans, point-identity inputs, and Qdrant index declarations. The composed Qdrant payload remains an owned JSON object rather than a global full-payload Rust type.

Rationale:
- External research indicates that pervasive trait-object use is a poor fit for schema-bearing data and persistence boundaries.
- Concrete orchestration contracts are easier to serialize, migrate, debug, and share, while independent payload providers retain flexible JSON ownership.
- Trait-based seams remain useful where runtime behavior selection is genuinely needed.

Alternatives considered:
- Use trait objects broadly for most cross-layer contracts: rejected because it hides schema, complicates serialization, and increases object-safety friction.

### Decision: Place the complete semantic capability bundle under one root module
The root library SHALL expose one private `semantic` module for semantic indexing and retrieval functionality. It SHALL own shared document contracts, `extraction`, `chunking`, artifact cache/storage, indexing-state storage, retrieval/vector contracts, and indexing orchestration. MinerU SHALL be implemented below `semantic::extraction::mineru`; generic modules SHALL not depend on MinerU types. This is a deliberate V1 cohesion choice; later restructuring into narrower internal modules or crates is deferred until stable capability interaction contracts justify it.

### Decision: Providers own document, chunker, rendering, and typed document provenance models
The Rust indexing pipeline will not introduce a shared provider-neutral Document in V1. Each ContentProvider owns its concrete document/content type, chunker, optional rendering model, and typed provider provenance; shared contracts exist only where all providers must converge before persistence and retrieval.

Planned abstraction boundaries:
- An extraction integration layer that produces an `ExtractionResult` with artifact-bundle reference and extraction identity.
- Concrete provider documents such as MinerUDocument, each with provider-owned deterministic chunking and optional renderers; later providers add their own contracts in later changes.
- Shared `Chunker<Input, Output>` and specialized-chunk contracts in one semantic chunk-contract module; provider-specific implementations live inside their ContentProvider submodule.
- A validated materialization boundary from specialized chunk output to deterministic point-identity inputs and provider-owned flat chunk JSON.
- Provider-owned deterministic renderers or views that do not affect chunk identity.
- Shared retention/retrieval traits owned by semantic storage; provider-specific artifact-bundle implementations live inside their ContentProvider submodule. Storage uses trait-bounded helpers and enum dispatch without deserializing provider-native types.

MinerU owns the pure `derive_document_identity(opaque_canonical_source_identity_bytes, extraction_processing_identity)` producer for newly materialized documents. Its SHA-256 preimage is the literal domain bytes `b"zotero-mcp/mineru-document/v1\0"` followed, in order, by canonical opaque source-identity bytes, extraction-processing identity UTF-8 bytes, and `MINERU_PARSER_SCHEMA_ID` UTF-8 bytes, each prefixed by its own unsigned 32-bit big-endian byte length. Length overflow is rejected, not truncated; output is lowercase SHA-256 hex. The orchestrator supplies canonical `AttachmentFreshnessIdentity` bytes from Zotero metadata, not PDF contents; the provider helper neither interprets Zotero fields nor depends on its SDK. Parser compatibility is the semantic decoder contract (currently `content_list_v2/2`), distinct from a schema-bytes integrity hash.

On valid reuse of the same supported source/processing/parser identity, carry the existing ledger document ID verbatim rather than regenerating or replacing it; invoke the producer only for new document materialization. The ID is not derived from an artifact manifest, cache key/format/path, PDF/document content, locations, payloads, renderers or collection. Cache relocation or format changes therefore cannot alter it. This approved stable rule supersedes the former artifact-manifest-plus-schema-digest row below; it fills the previously unwired provider-document identity producer without a global PointIdentity contract version, new UUID input field or changed UUIDv5 preimage encoding.

#### Scenario: Cache relocation and replay preserve document identity
- **WHEN** a valid retained document is replayed or its cache is moved/repacked while supported source freshness, extraction processing and parser compatibility remain unchanged
- **THEN** orchestration carries its existing ledger document ID verbatim, so cache paths/format and schema-only cosmetic byte changes do not churn document or derived point IDs
- **AND** genuinely new document materialization uses the provider helper; source bytes `[1, 2, 3]`, processing `processing` and parser `content_list_v2/2` yield `99a4eee029d32895e31cbb5457152b15ac5326e11e217c0a477ddf9a13ebae5c`

Rationale:
- The user wants later OCR strategies to be pluggable without requiring a lossy common projection or a global provider/chunker compatibility matrix.
- Metadata propagation must happen at the chunk boundary, not as an afterthought.

Initial location/payload model:
- deterministic output ordinal for every chunk.
- optional provider-owned semantic paths, node references, page anchors, and bounding boxes when a ContentProvider supplies them.
- every serialized provider field uses one canonical name and stable type/cardinality. MinerU uses plural array fields `pages`, `bounding_boxes`, `semantic_paths`, `node_types`, and `content_types` even for one value. Bounding-box entries preserve extracted `{ page, bbox }` pairs and semantic paths use lists of path lists, so chunks can aggregate multiple nodes without singular-key alternatives.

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
- Artifact entries use validated non-empty normalized relative POSIX names. Collection rejects absolute paths, parent traversal, drive prefixes, NUL, duplicate normalized names, non-regular files, and symbolic links.
- Cache publication writes a unique temporary ZIP in the destination directory, successfully finishes it, and atomically renames it to the deterministic cache path. A concurrent valid destination is validated and reused rather than overwritten.
- Cache reads reject unsafe or duplicate names, require successful complete ZIP/CRC traversal, and apply provider-local required-artifact validation.
- An invalid cache entry is removed. If the source PDF remains available, orchestration re-extracts it; otherwise the target fails while retaining its last successful ledger/Qdrant generation.
- Extraction-stage ledger completion occurs only after validated cache retention succeeds. V1 adds no arbitrary artifact count/size quotas.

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
The artifact cache key will include deterministic `AttachmentFreshnessIdentity` from Zotero metadata together with provider ID, provider version, extraction options, and provider-document parser schema version.

Rationale:
- The same bytes may yield different extraction output under different providers or parsing options.
- Cache reuse remains correct across provider or mapper upgrades.
- This keeps extraction cache reuse scoped to Zotero attachment freshness and extraction processing without hashing the complete PDF solely for staleness detection.

### Decision: Preserve full source metadata in payload parts
Each upserted Qdrant point will include every selected parent-item field exposed by the curated Zotero domain contract under `zotero.parent_item`, curated attachment metadata under `zotero.attachment`, and provider/chunker facts in the flat `chunk` object. “Full Zotero metadata” never means raw SDK types, HTTP responses, or backend-routing details.

Rationale:
- Downstream Rust tools need full deserialization and document lineage.
- Reconstructing missing metadata later would add brittle joins and network lookups.

### Decision: Keep invalidation provenance in orchestration state and project relevant facts into payload parts
The indexing ledger retains concrete provenance required for invalidation and synchronization. Payload providers project user-facing provider/chunker facts into the flat chunk JSON without requiring the Qdrant payload to reproduce the ledger's typed provenance structure.

Rationale:
- Invalidation state and retrieval metadata have different responsibilities and need not share one global serialized shape.

Purpose of the provenance model:
- Provenance is primarily an invalidation and synchronization contract.
- It records which source state and which extraction-processing identity a semantic record depends on.
- It is not the primary carrier of attachment bundle paths, chunk location, or full Zotero metadata.

Nested provenance shape:
- `content_provenance`: which Zotero item/attachment/version or equivalent source identity the record depends on
- `extraction_provenance`: which provider, provider processing identity, and parser schema produced the provider document
- `provider_provenance`: provider-specific facts represented as a typed local value during provider processing and, when persisted in the SQLx ledger, as an explicit tagged union variant; Qdrant payload materialization projects only provider-owned retrieval facts into `chunk`

Provider-local provenance SHALL use typed provider contracts for orchestrator decisions. The provider/chunker materializer decides which relevant facts are included in its untyped chunk payload part.

Not part of provenance:
- artifact bundle references
- chunk location values
- the full Zotero metadata object already attached elsewhere on the chunk/payload

### Decision: Derive deterministic Qdrant point IDs from processing identity and ordinal
The Qdrant point UUID will be derived from stable parent/attachment keys, `AttachmentFreshnessIdentity`, extraction-processing and provider-document identities, chunker identity/configuration, and deterministic chunk ordinal so upserts remain idempotent.

Rationale:
- Reindexing unchanged content should update existing points rather than create duplicates.

Chunk identity basis:
- attachment-freshness identity
- extraction-processing and provider-document identities
- chunker identity, version, and configuration fingerprint
- deterministic output ordinal

Payload values, normalized content, Zotero metadata, and location enrichment SHALL NOT alter point identity.

Renderer identity SHALL NOT alter chunk identity; it applies only to rendering-cache reuse.

Identity and invalidation contracts are deliberately separate:

| Identity | Canonical source and representation | Invalidates |
|---|---|---|
| `ProviderId` | Closed V1 value `mineru` | Provider pipeline/cache dispatch |
| `AttachmentFreshnessIdentity` | Configured library identity, attachment key, filename, optional `md5`, optional `mtime`, and known byte length; absence encoded explicitly and independent of local/Web transport | Extraction and all downstream stages |
| `ZoteroObservationIdentity` | Local/Web source kind, source-specific object version, and local `Zotero-Server-ID` where applicable | Metadata refresh and source cursor only; never point/cache identity |
| Extraction processing | Provider ID, pinned package/version, and ordered effective CLI arguments; SHA-256 of deterministic structured encoding | Extraction cache |
| Parser compatibility | Provider-owned `MINERU_PARSER_SCHEMA_ID`, currently `content_list_v2/2`, names the supported semantic decoder contract | Extraction-cache/document compatibility; semantic changes require an intentional compatibility-ID decision |
| Schema integrity | SHA-256 of checked-in composed schema bytes, independently checkable as integrity evidence | Schema integrity/generation verification; cosmetic byte changes do not implicitly change cache or point identity |
| Artifact manifest | SHA-256 of sorted artifact names paired with each artifact byte digest | Cache integrity and artifact validation; not the provider-document ID producer |
| Provider document | Existing supported ledger ID carried verbatim on valid reuse; for new materialization, provider-owned domain-separated SHA-256 of length-prefixed canonical source identity, processing identity and parser compatibility ID as defined above | Chunk materialization; no cache-location/format or content-derived identity |
| Chunker | Chunker ID/version plus SHA-256 of deterministic chunker configuration | Point set and vectors |
| Provider payload version | Provider-owned positive `u32` | Complete payload rebuild; vectors only when selected input digest changes |
| Curated Zotero payload | SHA-256 of canonical composed Zotero JSON; all metadata lists use documented stable ordering, including source ordinal for creators and value order for tags/collections/relations | Payload rebuild; vectors only when selected input changes |
| Vector input | SHA-256 of the exact selected UTF-8 string; absent optional input has no digest/membership | One named vector |
| Plan | SHA-256 of the complete immutable desired-job encoding | Confirmation compare-and-set |

Effective MinerU argument order is preserved rather than sorted. The extraction-processing identity and artifact cache key remain distinct: the cache key additionally incorporates attachment freshness and parser compatibility identity, not cosmetic schema-bytes integrity changes. Neither cache key nor artifact manifest is the provider-document ID producer. V1 intentionally trusts Zotero freshness metadata for file-staleness detection rather than hashing complete PDF bytes.

### Decision: User-selected indexing configuration selects one compatible provider capability profile
The indexing capability receives one explicit configuration describing exactly one selected extraction-provider profile and its compatible provider-owned chunking profile. MinerU is the only V1 provider. This configuration is an input to planning and execution, not a second independently resolved source-selector subsystem.

The orchestrator does not infer provider quality or select fallbacks. If the selected provider cannot produce a valid artifact bundle or document, it returns a structured failure to delivery. The user or developer decides whether to correct the selected configuration, source attachment, or provider behavior.

Rationale:
- The user can see and reproduce the exact provider capability configuration used by a job.
- A provider may expose supported chunking profiles without permitting arbitrary cross-provider chunker combinations.
- A provider fallback chain: rejected because it imposes an unrequested quality ordering and can hide provider failures.

Alternatives considered:
- Separate SourceSelector runtime seam: rejected because it duplicates orchestration policy without adding a substitution need.
- Globally configurable provider/chunker matrix: rejected because it permits unsupported combinations and weakens provider ownership.

### Decision: Parent orchestration owns Zotero metadata and content provenance
Target resolution and orchestration own configured library identity and every item/attachment field exposed by the curated Zotero domain contract. They construct `ContentProvenance` and pass it into the selected provider pipeline. A provider owns only extraction facts and its typed provider-local document provenance. Materialization combines those values into persisted orchestration state and payload parts; providers do not query or reinterpret Zotero transport or raw SDK types.

### Decision: Semantic orchestration plans before mutation; delivery owns dry-run output
Every `index extract`, `index add`, and `index sync` invocation first resolves targets and produces a concrete job plan from the selected configuration, current Zotero domain values, durable ledger records, and local artifact cache. Semantic orchestration exposes this deterministic plan to delivery and execution. The delivery layer owns `--dry-run` command handling and renders the plan without extraction, cache writes, ledger writes, embedding requests, vector writes, or external vector-database calls.

For `extract`, the internal execution plan may retain an ephemeral local path required by MinerU, while its delivery-safe view reports only source kind, filename, known size, selected provider/extractor profile, and extraction/cache intent. Raw local paths SHALL NOT appear in dry-run rendering, serialized user-facing plans, snapshots, diagnostics, or errors. For `add`, planning classifies each target as extraction plus later chunk materialization, deterministic payload rebuild from an existing bundle, unchanged, or unavailable for the selected provider. When a reusable bundle is locally available, planning derives the provider document and chunks in memory and reports chunk count; it never calls an embedding service. Embedding request counts, text lengths, and Qdrant/database profile reporting are owned by `add-qdrant-semantic-ingestion-retrieval`.

### Decision: Phase 5 delivers real extract and plans-only vector workflows

The user approved Phase 5 as the SQLx ledger, orchestration/planning and real `index extract` slice; it is not the historical task-group 5 MinerU CLI replacement. `index add --dry-run` and `index sync --dry-run` use pure plans and read-only source/ledger/cache observations. They may reconstruct available local documents/chunks in memory, but do not execute extraction, download Web binaries, initialize embedding/Qdrant services, mutate state/cache, allocate jobs or advance cursors. Read-only inspection must not create directories/databases, run migrations, or recover/claim jobs as an accidental side effect.

Non-dry add/sync may resolve targets and build a read-only plan before deciding whether the invocation needs the deferred vector runtime. Reject only actual deferred work with a clear unsupported-execution error (failed/nonzero), not queued/pending/applied/synchronized success; this is not a blanket guard before target resolution. Empty compatible selections, empty scoped intersections and current unchanged targets may return `no_work` when no operations remain. That planning performs no writable ledger opening/migrations, jobs/claims, cursor/stage advancement, cache publication/repair/removal, source/model downloads, embedding/Qdrant credential resolution, model loading, clients or mutations. Existing Zotero metadata reads/authentication remain allowed. Empty-ledger sync is ledger-first and returns without constructing any Zotero/provider/embedding/Qdrant runtime or writer guard. Required work must not be hidden as no-work. Real extract remains enabled and may stage/download its source, run MinerU, publish a validated bundle and commit extraction-stage state without chunk/vector completion.

Ledger persistence, generation allocation, job/recovery/confirmation CAS and pruning APIs may be implemented and exercised with controlled test-double confirmations. Those tests prove lifecycle behavior, not real Qdrant application; production add/sync must not enqueue jobs for an unavailable executor or manufacture confirmations. Later `add-qdrant-semantic-ingestion-retrieval` phases own enabling collection reconciliation, embedding and Qdrant mutations, and the eventual full upsert/sync behavior remains unchanged. Task 1.10 remains unchecked until actual Web streaming and the full runtime atomic immutable-job/cursor path are verified; lifecycle doubles alone do not satisfy that integration gate.

### Decision: Extraction and indexing state are explicit orchestrator-owned stages
The orchestrator owns the allowed lifecycle states and transitions. A successful `index extract` persists a validated artifact bundle and records extraction-stage state, but does not chunk, embed, or vector-upsert. `index add` may reuse that state to chunk and plan/perform later ingestion. Ledger state is advanced only after the corresponding stage succeeds; vector-sync completion is committed only after an idempotent vector write succeeds. A retry after an uncertain vector-write outcome repeats deterministic upserts rather than treating Qdrant as the state authority.

The MinerU V1 provider participates in artifact-bundle retention. Later providers define their own retention behavior in later changes.

For a vector-synchronized target, the ledger retains a manifest identity and enumerable prior deterministic point IDs paired with their embedding-profile vector names. The manifest identity detects a membership change cheaply; the retained members identify obsolete profile vectors when rechunking produces a smaller or otherwise changed set. A hash alone cannot safely support stale-point removal. The later Qdrant capability may delete a whole point only once the ledger establishes that no embedding-profile vector memberships remain.

The orchestrator is the sole ledger operator. It persists one immutable desired vector-sync job and dispatches a concrete `VectorSyncPlan` containing job identity, configured library identity, attachment target, Qdrant collection, desired generation, plan digest, desired point IDs and complete payload/input snapshots, each desired vector's configured profile/path/input/digest, and prior point/vector memberships for that collection. Qdrant ingestion computes required embeddings before mutation, applies the plan, and returns a `ConfirmedVectorSync` carrying the matching library/target/collection/job/generation/digest and desired resulting memberships. Only the orchestrator validates that result and conditionally commits the ledger transition. Complete snapshots exist only for pending/retryable immutable jobs and may be pruned after terminal application; steady-state target/membership rows do not duplicate payloads. The Qdrant capability never persists jobs or reads/writes SQLx state directly.

The primary `sqlite-index-state-contract` owns both distinct generation guards. Concrete `VectorSyncPlan` and `ConfirmedVectorSync` carry `target_generation` for the immutable collection-target job/CAS AND `schema_generation` plus `schema_digest` for the applied collection schema. A schema generation is shared by many target jobs and cannot stand in for their independent target generations. Match target_generation with the active job/generation/plan digest on completion and validate the schema binding separately; tests cover both mismatches independently, including target generations changing under one unchanged schema. The current plan type's schema_generation alone is insufficient; adapt its constructors/digest/confirmation checks without changing point identity or introducing a second handoff contract. Phase-5 test doubles carry both guards but cannot confer production vector success.

Each desired vector and normalized applied membership also carries a semantic `embedding_profile_digest` (32-byte BLOB in SQLite) alongside its profile identifier and selected-input digest; a stable profile name and input cannot hide changed embedding semantics. Construction and immutable snapshot replay verify `input_digest == SHA256(input.as_bytes())`, even when the outer canonical snapshot digest is valid. Before NEW job enqueue, prior `(point, vector)` pairs must equal the database-persisted set for that exact collection target, including retired pairs, not another target's memberships. Idempotent reuse of an existing/applied immutable job retains its original prior-history binding rather than rewriting it to match the post-application set. If any SourceInterval draft fails these or another enqueue fence, the entire SQLx interval transaction rolls back jobs/target updates/cursor advancement. Ordinary synchronization preserves retired vectors and must not delete points still protected by retired memberships.

The application SHALL use `PointIdentityInputs` as the only durable Qdrant point-identity contract. It includes configured library identity in addition to target and provider-processing identities. Existing content/location-derived `ChunkIdentity` values are not Qdrant point IDs and SHALL be removed from the durable materialization boundary. Content and payload digests MAY be retained solely for change detection.

### Decision: Serialize V1 ledger dispatch per library/target/collection scope with generation guards
V1 permits one active dispatch per configured library, attachment target, and Qdrant collection. Every synchronization scope has a monotonic desired generation and an active job identifier. A newer desired state is not dispatched until the active immutable job reaches a terminal state or is replayed after restart. Completion uses an atomic SQLx compare-and-set against library, target, collection, active job, generation, and plan digest. A stale confirmation cannot advance another library, collection, or newer desired state. V1 does not introduce distributed workers or leases.

V1 additionally permits only one writable process per ledger: acquire native OS ownership before database mutation/migrations/recovery, retain it across external work without holding a SQLite transaction, and release it only after graceful SQLite close. A second writer receives retryable busy before recovery and cannot reset the owner's live `dispatching`/`reconciling` rows. A successor can recover interrupted work only after acquiring ownership; OS ownership release, not PID-staleness heuristics, leases or distributed coordination, establishes that boundary. Read-only planners neither acquire/create guard artifacts nor migrate/recover state. This is the intended ownership contract, not a claim that main's integration and cross-process verification are already complete.

### Decision: Distinguish metadata payload changes from metadata-only indexing
V1 does not create metadata-only documents. When Zotero parent or attachment payload metadata changes while `AttachmentFreshnessIdentity` and provider processing identities remain stable, the orchestrator reuses the retained extraction bundle, deterministically rebuilds chunks and the complete payload, and delegates per-vector selected-input comparison to Qdrant ingestion. Extraction is not rerun; only vectors whose selected input or profile identity changed are regenerated.

### Decision: Distinguish temporary target unavailability from confirmed removal
Transient Zotero/API/source failures preserve the last successful ledger generation and Qdrant points. Confirmed parent/attachment deletion, trash, detachment, or loss of V1 PDF compatibility creates an immutable deletion job from retained point/vector memberships. The ledger marks the target removed only after confirmed Qdrant deletion. A collection-selection change alone does not delete a target.

Removal proof must be positive source-domain evidence: omitted `parentItem` does not prove detachment, and missing/unrecognized MIME does not prove incompatibility. `ConfirmedDetached` requires fresh metadata naming a known canonical parent different from the indexed parent. Valid explicit known non-PDF MIME or an incompatible item-type change may establish `ConfirmedIncompatible`, distinct from a generic unknown-eligibility warning. Relationship, trash and MIME/type evidence stays outside curated payloads; omitted payload fields cannot manufacture removal proof. Incomplete/unknown observations preserve prior successful state unless independent positive evidence establishes removal.

### Decision: Use pinned SQLx for the durable indexing-state adapter
The first durable indexing-state adapter SHALL use `sqlx = 0.9.0` with SQLite and `default-features = false`, enabling `runtime-tokio`, `sqlite`, `sqlite-bundled`, `migrate`, and `macros`. It SHALL use embedded migrations from `./migrations`, checked-in `.sqlx` offline query metadata, and `build.rs` change tracking for migrations. The adapter opens SQLite with create-if-missing, WAL journal mode, a five-second busy timeout, foreign keys enabled, `FULL` synchronous mode, and initial maximum pool size one.

Raise Cargo `rust-version` from 1.88 to 1.94 to honor SQLx 0.9.0; this is the approved toolchain floor, not a dependency downgrade or an attempt to compile this pin under the old floor. Registry feature evidence confirms `sqlite-bundled` exists in 0.9.0; the `sqlite` alias additionally enables deserialize/load-extension/unlock-notify support. Retain the approved feature list unchanged rather than declaring a listed feature invalid or silently substituting a narrower alias. This is adapter implementation, not replacement of a present rusqlite dependency. Preserve the checked-query/offline `.sqlx` requirement: runtime-only query APIs are not a substitute for the mandated checked queries and metadata verification. Migration/open settings above and the no-external-await transaction rule remain unchanged.

The state-store port remains a synchronous-domain conversation expressed in concrete records and deterministic transition results; the async SQLx adapter performs database I/O at the integration boundary and owns connections, migrations, row mapping, and short-lived transactions. SQLx calls run directly from async orchestration rather than through `spawn_blocking`. The implementation SHALL NOT hold a database transaction or borrow across Zotero, MinerU, embedding, or Qdrant awaits.

Rationale:
- SQLx provides checked query support, migrations, and async SQLite access compatible with the established external-I/O boundary.
- A state-store port preserves focused in-memory test doubles without abstracting every semantic component.
- Bundled SQLite preserves single-binary operation without requiring a system SQLite installation.

Alternatives considered:
- Introduce rusqlite: rejected for this capability because its synchronous access would require additional blocking isolation in the async orchestration path; no current rusqlite adapter needs replacement.

### Decision: Defer embedding and vector schema contracts to Qdrant semantic ingestion and retrieval
This change does not establish embedding-model, multivector, hybrid-search, reranking, Qdrant collection, or vector-write contracts. It stops at deterministic target resolution, extraction, document construction, chunk materialization, and state planning. `add-qdrant-semantic-ingestion-retrieval` owns embedding/Qdrant planning and execution, including any cost reporting based on materialized chunks. Indexing and retrieval must ultimately use one shared Qdrant client, configuration source, and collection-schema contract.

## Risks / Trade-offs

- [MinerU CLI output layout or supported flags can change across releases] → Pin the package version, include its version and effective arguments in extraction identity, and validate required output artifacts for the supported profile.
- [MinerU CLI can run for a long time] → Default to no deadline, expose an opt-in timeout, and kill/reap only for explicit cancellation or configured timeout.
- [Extraction and parsing can fail or be expensive] → Require an explicit provider profile and return its failures without applying an inferred fallback.
- [Cached ZIP artifacts may consume significant disk space] → Treat them as cache data with deterministic keys and eventual cleanup policies.
- [State/data directory behavior differs by OS] → Make the directory selection target-aware and explicit in the contract.
- [Too much runtime polymorphism could obscure persisted schema] → Restrict trait-based abstraction to runtime behavior seams and keep stored/shared data concrete.
- [Full metadata duplication increases storage usage] → Preserve complete provider-owned payload parts because deterministic payload reconstruction and retrieval context are required.
- [Provider payloads may drift] → Require one provider-owned flat object contract with fixed field names/cardinalities and reviewed Qdrant index declarations.
- [Generic provenance cannot deserialize unknown provider types] → Keep typed provider provenance in static provider/orchestration paths and project retrieval-facing facts into provider-owned payload JSON.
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
3. Add MinerU-native chunking, `PointIdentityInputs` and flat chunk-payload materialization, local artifact caching, SQLx indexing-state tracking, and extract/add/sync planning.
   Phase 5 raises MSRV to 1.94, implements the pinned SQLx adapter and testable ledger lifecycle plus real extraction; add/sync vector work remains pure/dry-run only with fail-fast production execution guards. This is not completion of real vector commands or task 1.10's full runtime Web/atomic-cursor integration.
4. Define and implement the shared embedding/vector and Qdrant collection contract in a later planning phase before enabling vector writes.
5. Add a remote MinerU or alternative document-extraction backend in a later change if needed.

Rollback is achieved by disabling indexing jobs without affecting the Rust MCP query or Zotero core contracts.
