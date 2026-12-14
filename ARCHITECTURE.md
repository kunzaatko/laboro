# Architecture

ZoteroMCP is a single Rust binary that exposes Zotero research assistant
workflows via MCP tools and an `index` CLI. Its implemented foundation includes
the Zotero bounded context and semantic extraction, document, chunking,
provenance, and artifact-cache contracts. The Phase-5 foundation is implemented:
the CLI has extraction-stage execution and read-only add/sync planning backed by
SQLx state. An internal Qdrant integration can preflight and reconcile
native collection schemas from a confirmed internal plan, but it is not wired
into the production `index` CLI. This is not end-to-end vector indexing:
embedding, point writes, and semantic retrieval remain unavailable, and
production `index add`/`index sync` do not yet call the Qdrant schema integration.

The semantic capability is intentionally one bundle under `src/semantic/`.
It owns shared contracts and provider-specific implementations. The current
V1 provider is MinerU, invoked as a one-shot local `uvx` child process.
V1 has no full-text provider, metadata-only provider, or provider fallback;
those are not alternate indexing paths.

## Capability Status

### Implemented foundation

- Zotero reads prefer the local API and may fall back to the authenticated web
  API when the local path fails; writes use the web API through the bounded
  Zotero capability.
- The `semantic` bundle contains extraction, provider-owned documents and
  chunkers, provenance, artifact retention, and cache contracts. MinerU output
  is retained as a lossless artifact bundle and parsed into a `MineruDocument`.
- MinerU V1 is one-shot only: the configured pinned MinerU CLI is launched via
  `uvx` for one source document. There is no MinerU HTTP endpoint, session
  supervisor, readiness probe, task-polling loop, or provider fallback.
- Provider-owned documents and chunk payloads remain provider-specific. There
  is no provider-neutral `Document` or canonical `IndexChunk` persistence
  contract.
- The internal Qdrant integration has typed resolved settings and collection
  shapes. It can inspect and create collections, add configured named vectors,
  and reconcile declared payload indexes. The integration is not composed into
  the CLI or production add/sync flow; these capabilities do not enable point
  writes or embedding.
- Qdrant's optional `api_key_env` is a reference to an environment variable,
  not the secret itself. Omitting it configures an unauthenticated server. A
  supplied reference that is unset or empty fails only when a Qdrant client is
  activated; configuration loading and dry-run planning do not resolve the
  secret, model, or connection.

### Current Phase-5 extraction and planning scope

- `index extract` resolves curated Zotero source metadata, checks the artifact
  cache, and can execute the pinned MinerU provider on a cache miss. Successful
  execution retains and validates the complete provider bundle, then records
  extraction-stage SQLx state. Real extraction does **not** chunk, embed, or
  write vectors.
- `index add --dry-run` and `index sync --dry-run` plan from current source
  metadata, the read-only ledger, and cache observations. When a valid bundle is
  available, a plan may parse it and materialize provider chunks in memory; a
  dry-run does not execute extraction, download Web bytes, write cache/state,
  allocate jobs, or call embedding/Qdrant services.
- A valid artifact-cache hit is checked before source-byte resolution. Planning
  therefore avoids local-file lookup and Web-byte access when the bundle is
  reusable.
- Non-dry add/sync work that requires vector execution is rejected before job
  queueing or source/state/cache mutations. The internal Qdrant schema
  integration does not change this guard: production add/sync do not yet invoke
  it. Read-only planning can return no-work for empty or unchanged selections.
  An actually empty sync is ledger-first and returns no-work without
  constructing Zotero runtime clients or creating a ledger, even when vector
  runtime configuration is absent.
- The CLI is the only new delivery surface in this stage; no semantic MCP tools
  have been added. Embedding runtime, Qdrant point writes, and semantic
  retrieval remain unavailable. The Qdrant schema adapter is an internal seam
  not yet composed by the CLI; it is not a production add/sync executor.

The SQLx adapter uses bundled SQLite, embedded migrations, and checked-query
metadata. Its six table groups are `targets`, `collection_targets`,
`point_memberships`, `sync_jobs`, `zotero_sync_cursors`, and
`collection_schema_state`. Writable opens use WAL, `FULL` synchronous mode,
foreign keys, a five-second busy timeout, and a single-connection pool. V1 is
limited to one writable process per ledger. An OS-held writer guard spans
writable open, recovery, execution, and graceful SQLite close. Read-only
planning is independent of that guard and must not
perform writer recovery or other writes. The OS guard protects the writable
process lifetime; it is not a SQLite transaction held across external awaits.

The immutable `VectorSyncPlan` / `ConfirmedVectorSync` handoff and transactional
job lifecycle are implemented and tested with controlled callbacks. The semantic
orchestrator is the sole ledger operator. The internal Qdrant collection-schema
adapter can preflight/create collections and reconcile named-vector and payload
index schemas, but is not wired to the CLI or a production vector executor.
Stable source-reconciliation reads are also not connected to runtime
job-batch/cursor advancement; that integration remains pending under task 1.10.
Embedding, point writes, and retrieval are unavailable. The existing non-dry
add/sync guard remains in force.

### Planned semantic MCP response

The planned `zotero_semantic_search` response is a concrete delivery contract:

```text
{ summary, context: { library }, results: [{ point_id, score, payload }], warnings? }
```

It omits backend source, retrieval profile, collection, embedding/vector
details, vectors themselves, and per-item partial failures.

## Top-Level Shape

Single binary with the current `mcp` and semantic `index`
subcommands, organized as a Cargo workspace with
a root crate (`zotero-mcp`) and a tests member (`zotero-mcp-tests` at
`tests/`):

- `mcp` — serves the MCP server (stdio transport in the current implementation)
- `index` — extraction and plan-oriented workflows; `extract`, `add`, and `sync`
  are not all executable end-to-end because vector execution is unavailable

```
zotero-mcp
├── mcp                    # serves MCP tools (thin handlers over shared services)
└── index                  # extraction and plan-oriented workflows
```

Both entry points reuse semantic capability modules — they are thin adapters
over the same contracts, never calling MCP tools internally.

### Workspace structure

```
zotero-mcp (root crate)
├── src/                   # main crate: binary + lib (test_support re-exports)
│   ├── delivery/           # current CLI and MCP adapters
│   ├── semantic/           # semantic capability bundle
│   └── zotero/             # bounded Zotero capability
├── tests/                 # zotero-mcp-tests workspace member
│   ├── src/
│   │   ├── lib.rs         # shared test support (fixtures, guards)
│   │   ├── support.rs     # bootstrap/sync/cleanup helpers
│   │   └── write_guard.rs # RAII write-fixture guard
│   └── tests/
│       ├── integration.rs         # integration test entry point
│       └── integration/           # read, write, and shared helpers
├── openapi/               # Zotero web API OpenAPI spec (Progenitor input)
├── schemas/               # checked-in MinerU inputs and Zotero catalog/overlay
├── build_support/         # focused build-time schema and client generators
├── scripts/               # developer-only schema maintenance tools
└── build.rs               # small build-support coordinator entry point
```

The tests workspace member depends on the root crate via a path dependency
and accesses a narrow `test_support` module that re-exports the minimal types
needed for fixture management and integration tests. Internal module
structure is not exposed — the tests member imports from `test_support`
rather than from internal modules directly.

## Module Map

The current source layout has delivery, Zotero, and semantic capability
boundaries. The semantic bundle is the sole ownership location for indexing,
extraction, chunking, artifact storage, SQLx state, orchestration, and the
planned vector synchronization and retrieval capabilities. Indexing, state,
and retrieval responsibilities live under
`src/semantic/` and the Zotero-side curated contracts under `src/zotero/`.

| Module | Owns | Must not know about |
|---|---|---|
| `delivery` | CLI and MCP adapters | semantic/Zotero implementation details |
| `zotero` | bounded read/write contracts and API routing | semantic internals, MCP presentation |
| `semantic` | one capability bundle for extraction, provider documents/chunkers, artifacts, state, orchestration, and planned vector/retrieval contracts | delivery presentation, raw Zotero clients |
| `semantic::extraction::mineru` | MinerU CLI integration, artifact bundle, document, and native chunker | other providers' types |

## Build-Time Schema Generation

The root `build.rs` resolves Cargo's manifest and `OUT_DIR`, then delegates to
the private `build_support/` tree. It does not own the generators themselves:

| Module | Responsibility |
|---|---|
| `coordinator` | Order generation and register Cargo rerun inputs |
| `output` | Parse, format, and write generated Rust under `OUT_DIR` |
| `zotero` | Generate the Progenitor SDK and typed `httpmock` helpers |
| `zotero_schema` | Validate the checked-in Zotero catalog/provenance and curated overlay; augment the read-side OpenAPI document and generate curated records/projection source |
| `mineru` | Compose checked-in MinerU schemas and run Typify |

Generated outputs include `codegen.rs`, `httpmock.rs`,
`zotero_payload_fields.rs`, `zotero_source_projection.rs`,
and `content_list_v2.rs`. They live in Cargo's `OUT_DIR`,
not in checked-in source. The generated MinerU parser types are included
inside the private MinerU module; handwritten exhaustive accessors live beside them. Zotero includes the generated records and
SDK-to-domain source adapters in its private capability: the parent and
attachment source paths populate the complete approved curated DTOs, including
changed-item reads and resolved collection memberships. Generated SDK types
remain inside Zotero and are not part of MCP or semantic DTO contracts. These
source and payload-building foundations are separate from physical Qdrant and
embedding execution, which remain unavailable in this phase.

### Zotero catalog and curated projection

`schemas/zotero/api-schema.json` is a checked-in snapshot of the native catalog
served by `https://api.zotero.org/schema`. Its paired
`api-schema.provenance.json` records the source URL, catalog version, response
ETag (or `null`), and SHA-256 of the response bytes. The build verifies this pair
offline and fails closed on a mismatch. A GitHub catalog snapshot may have a
different revision and is not interchangeable with the API-served snapshot.

`payload-overlay.json` is the explicit allowlist for curated parent-item and
attachment payload fields, their source category and shape, and nested-record
rules. The catalog supplies native field identities; `baseField` describes a
relationship and never renames a wire field. Catalog membership alone never
adds a payload field. Protocol/envelope values and curated aggregates absent
from the catalog are admitted only through explicit overlay entries. The
generated records are concrete curated data contracts; SDK response types stay
within Zotero.

Refresh is a deliberate developer action, not part of a build. See
[`schemas/zotero/README.md`](schemas/zotero/README.md) for the source choice,
refresh command, review procedure, and offline-build behavior.

### MinerU schema projections

The checked-in `schemas/mineru/content_list_v2.schema.json` and per-content
schemas under `schemas/mineru/content/` are inferred inputs. Build-time
composition leaves those files unchanged, creates the discriminated schema,
and applies a documented compatibility overlay: `bbox` is optional and nullable
with integer-array values. The same composed schema drives Typify and generated
accessors. Missing or null boxes mean no location; they are not replaced with
zero coordinates. A present box is validated as exactly four coordinates
before it is used. Generated traversal reads actual nested string `type`
discriminators from typed source shapes (and only inspects values represented by
an existing unconstrained schema leaf); it does not guess modality labels from
content such as HTML or math text. Provider-specific text extraction remains
handwritten.

Parser compatibility identity and payload schema version are separate
dimensions: the parser identity describes the schema used to decode source
documents, while the payload version describes serialized chunk facts. The
provider defines `MINERU_PARSER_SCHEMA_ID` as `content_list_v2/2` and sets
`MINERU_CHUNK_PAYLOAD_VERSION` to 2; neither is the chunker algorithm version,
which remains 1. Generic historical fixtures may still contain
`content_list_v2/1`; that does not change the provider's current identifier.
These provider-level version declarations and payload construction do not
implement indexing orchestration.

## Layering

```
CLI / MCP handlers (thin adapters, anyhow errors)
        ↓
semantic and Zotero capability modules (domain contracts and orchestration)
        ↓
external integration boundaries (Zotero APIs, MinerU CLI, planned Qdrant)
```

- **CLI / MCP handlers**: user-facing; `anyhow` errors; adapt capability modules to
  the CLI or MCP tool surface
- **Capability modules**: domain logic and concrete contracts. The `semantic`
  bundle will be reused by `mcp` and `index` without routing internal calls
  through MCP.
- **Integration boundaries**: transport/process clients for external services;
  MinerU V1 is a one-shot process boundary. Qdrant is an operator-managed
  external service; the application contains a schema-only integration, not a
  production point-write or retrieval path.

## Internal Architecture Rules

- Keep MCP handlers thin; they adapt capability modules to the MCP tool surface
- Keep Zotero read/write logic in the bounded Zotero capability reused by MCP
  and indexing; reads are local-first with web fallback, while writes are web-only
- Treat MinerU as an external CLI process behind a Rust integration layer; V1
  has no HTTP/session supervision or fallback provider
- Keep provider-owned document and chunk payload types inside their provider
- Use deterministic `PointIdentityInputs` for planned Qdrant point IDs
- Keep Qdrant execution behind semantic orchestration and its concrete
  `VectorSyncPlan`/`ConfirmedVectorSync` handoff
- In the planned index flow, Zotero metadata changes should trigger payload
  rebuild/resync without
  invalidating OCR cache when Zotero `AttachmentFreshnessIdentity` and OCR processing identity are
  unchanged

## Abstraction Rules

**Use traits for runtime behavior seams only:**
- extraction backends
- provider-owned chunkers
- focused payload-part providers for independently owned Zotero and provider/chunker roots
- storage/service adapters

**Use concrete structs/enums for shared data contracts:**
- provenance
- provider-owned documents and chunk payload fragments
- SQLx indexing-state records
- planned vector-sync and Qdrant configuration contracts
- MCP request/response models

### Trait discipline

- Use traits only where you need polymorphism, a test seam, or an extension
  point — not as a default abstraction strategy ([Rust API Guidelines — Flexibility](https://rust-lang.github.io/api-guidelines/flexibility.html))
- Prefer concrete types in the domain core; abstract only when there is a real
  substitution need
- If a trait is meant to be used as a trait object (`dyn Trait`), make it
  object-safe intentionally and document that intent
- Do not create trait hierarchies; prefer small, focused traits
- Trait seams (extraction backend, chunker, payload-part provider, storage adapter) exist primarily to enable
  test doubles — that is the dominant justification, not speculative extensibility
- `PayloadPartProvider` is a small intentional object-safe composition seam over built-in payload owners; it is not a plugin registry, does not create a trait hierarchy, and does not permit providers to access Qdrant clients

### Module visibility

- Default to private modules; use `pub(crate)` for internal boundaries
  ([Rust API Guidelines — Documentation](https://rust-lang.github.io/api-guidelines/documentation.html))
- Keep the public API intentionally small — internal implementation details
  should not leak
- The only genuine public API boundaries are the MCP tool surface and CLI
  public options; everything else is `pub(crate)` or private

## Error Handling

- `anyhow` at the binary boundary: CLI handlers, MCP tool handlers, and other
  user-facing code where context matters more than variant exhaustiveness
  ([anyhow docs](https://docs.rs/anyhow/latest/anyhow/))
- `thiserror` for library functions within the application: shared internal
  services, domain logic, and integration layers where callers need to match
  specific error variants
  ([thiserror docs](https://docs.rs/thiserror/latest/thiserror/))
- Never use `.unwrap()` or `.expect()` in non-test code; use `?` with context
- Zotero write conflicts return structured conflict responses instructing retry
  (optimistic concurrency via version preconditions)

## Async and Blocking

- Async lives at external I/O boundaries (MinerU child process, Zotero API, MCP
  transport, and planned Qdrant client)
- The domain core (chunking, provenance, payload construction, and orchestration
  decisions) stays synchronous — do not introduce `async` into domain logic
- MinerU V1 has one CLI transport; do not reintroduce sync/async provider modes
  or HTTP/session lifecycle into the architecture
  ([Tokio: Bridging with sync code](https://tokio.rs/tokio/topics/bridging))
- SQLx SQLite is the durable state adapter; its async database I/O is an
  integration-boundary concern and must not be replaced with an embedded
  synchronous SQLite client. Isolate other blocking work (file I/O) from async
  contexts with `spawn_blocking` when calling from async.

## Build, Test, Release

- Single binary: `cargo build --workspace` / `just build`
- Build-time schema generation reads checked-in inputs; builds do not fetch the
  Zotero catalog. Only the explicit `just refresh-zotero-schema` maintenance
  recipe uses the network.
- Lint: `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`
- Format: `cargo fmt` / `just format` (config: `rustfmt.toml`, `max_width=120`)
- Test: `just test` (runs `cargo nextest run --workspace --no-fail-fast`)
- Release: `just release <patch|minor|major>` (cargo-release + cargo-dist, signed
  tags, git-cliff changelog)
- Edition: 2024, stable Rust toolchain with minimum Rust 1.94 for SQLx 0.9
- One cargo feature, `test-support`, exposing the narrow `test_support` facade to the tests member; workspace with root crate + tests member

### Test groups

The workspace supports focused test execution via `just` recipes and nextest
filter expressions:

| Recipe | Scope | Command |
|---|---|---|
| `just test` | All tests (workspace) | `cargo nextest run --workspace --no-fail-fast` |
| `just test-unit` | Unit tests only (main crate) | `cargo nextest run --package zotero-mcp --no-fail-fast` |
| `just test-integration-read` | Read integration tests | `cargo nextest run --package zotero-mcp-tests -E 'test(read_integration)' --no-fail-fast` |
| `just test-integration-write` | Write integration tests | `cargo nextest run -E 'package(zotero-mcp-tests) & test(write_integration)' --no-fail-fast` |
| `just test-integration` | All integration tests | `cargo nextest run --package zotero-mcp-tests --no-fail-fast` |

The Qdrant native schema smoke test is ignored by default and never starts a
service as part of the test suite. For its explicit local-service setup and
command, see [Contributing](CONTRIBUTING.md#local-qdrant-schema-smoke-test).

### Read-fixture bootstrap/sync/cleanup

Read integration tests require a running Zotero instance with seeded fixtures.
The `zotero-mcp-test-helper` binary (in the tests member) manages the fixture
lifecycle:

1. **Bootstrap** (`read-tests-bootstrap`): syncs the local Zotero library with
   seeded fixture data so read tests have predictable items to query.
2. **Cleanup** (`read-tests-cleanup`): removes seeded fixtures after the test
   run.

```bash
just test-integration-read-bootstrap   # sync fixtures before tests
just test-integration-read             # run read integration tests
just test-integration-read-cleanup     # remove fixtures after tests
```

### Write-test guard pattern

Write integration tests create their own fixtures (collections and items)
rather than relying on shared pre-seeded mutable data. Each test run uses a
unique prefix (process ID + timestamp) to isolate its fixtures. A guard
(`WriteFixtureGuard`) manages the fixture lifecycle:

- **Normal completion**: explicit cleanup is awaited so remote teardown
  failures surface as test failures.
- **Unexpected exit**: the guard attempts best-effort cleanup during `drop`
  to minimize leaked fixtures (RAII fallback).

## Architecture Invariants

These rules must hold even if implementation details change:

1. MCP handlers are thin adapters — capability modules own the logic
2. CLI and MCP entry points reuse capability modules; no cross-calls through MCP tools
3. Zotero reads prefer the local API and fall back to the authenticated web API when local reads fail; writes go through the web API
4. MinerU V1 is a one-shot `uvx` provider with no fallback or HTTP/session supervision
5. Provider-owned documents and chunk payloads are not flattened into a global `IndexChunk`
6. Provenance serves invalidation/synchronization decisions, not artifact paths
7. SQLx indexing state is operated exclusively by the semantic orchestrator;
   Phase-5 read-only plans do not create/migrate a ledger or run writer recovery
8. Planned Qdrant writes use library-scoped UUIDv5 `PointIdentityInputs` and the `VectorSyncPlan` /
   `ConfirmedVectorSync` handoff
9. Planned semantic search (Qdrant) and Zotero-native search remain separate paths
10. Planned Qdrant jobs and memberships are collection-scoped; additive named
    vectors mark existing targets stale rather than silently changing their
    synchronized membership

## Change Guide

### Add a new MCP tool

1. Define the tool's request/response as **concrete structs** (not traits)
2. Implement the logic in the owning capability module (not in the MCP handler)
3. Add a **thin MCP handler** that adapts the service to the tool surface
4. The `index` subcommand should be able to reuse the same service without
   going through MCP

### Add a new Zotero field to the planned Qdrant payload

1. Add it to the Zotero-owned payload part under `semantic`
2. Add its provider-declared Qdrant field-index fragment
3. Update the collection/vector configuration contract if needed
4. Update the orchestrator-owned SQLx state if it affects invalidation logic
5. In the planned index flow, metadata-only changes to this field should trigger payload resync without
   OCR cache invalidation

### Add a new extraction provider

1. Add a provider module under `semantic::extraction`
2. Implement the extraction behavior seam and provider-owned artifact bundle,
   document, provenance, chunker, and payload materialization
3. Do not introduce a provider-neutral `Document`, fallback chain, or transport
   lifecycle without a new architecture decision

### Add a new chunking strategy

1. Implement the **`Chunker` trait** (runtime behavior seam)
2. Keep provider-owned output deterministic and assign a stable ordinal
3. For planned Qdrant persistence, derive the UUID from `PointIdentityInputs`,
   not content, location, metadata, or a global chunk record

### Change the Zotero read routing

1. Reads prefer the **local Zotero API** and may use the authenticated web API
  only after the local read path fails
2. Write paths use the **web API** and must never route through local even if
  local is reachable
3. Document the routing decision in the relevant OpenSpec change

## V1 MCP Tool Catalog

The MCP server currently exposes eight Zotero domain-level tools for the active
configured Zotero library:

### Read tools (local API)
- `zotero_search_items` — search items by query with filters, sort, pagination
- `zotero_get_items` — get items by key with optional expansions (notes, attachments, tags, relations, fulltext)
- `zotero_list_collections` — list collections with scope and pagination
- `zotero_list_tags` — list tags with filters and pagination
- `zotero_get_attachment_content` — get attachment content (metadata, fulltext, file reference, page text)

### Write tools (web API)
- `zotero_write_items` — batch item operations (create, patch, trash, notes, tags, relations, collections)
- `zotero_write_collections` — batch collection operations (create, rename, reparent, trash)
- `zotero_write_attachments` — batch attachment operations (attach file, replace file, trash)

### Configuration-scoped library selection
Library identity is sourced from MCP server configuration (environment variables),
not from per-call tool parameters. Every tool result includes the active library
identity in its `context` field.

### Structured output contract
Every tool returns a structured result envelope with:
- `summary` — short text description suitable for MCP content
- `context` — library identity, backend source, version context
- domain result data (items, collections, tags, or attachment)
- `page` — pagination metadata (returned, next_cursor) when applicable
- `warnings` — non-fatal issues
- `partial_failures` — per-item failures with retry guidance

### Cursor-based pagination
Search and list tools support opaque cursor-based pagination. Cursors are
base64-encoded offsets. The `Total-Results` header from the Zotero API is used
to determine if more results remain.

### Discriminated batch operations
Write tools accept arrays of discriminated operation objects with an explicit
`op` field. Operations are validated against allowed discriminators and
required fields. When both `set` and incremental `add`/`remove` are present
for the same mutation, the request is rejected as invalid.

### Optimistic concurrency
Mutations of existing objects require `expected_version` (forwarded as
`If-Unmodified-Since-Version`). Version mismatches return structured conflict
responses with `expected_version`, `server_version` (when available),
`message`, and `retryable` fields. Creates may accept an optional
`expected_library_version` for library-wide preconditions.

## Dependencies

Each dependency must be justified in its commit. Current core dependencies:

- CLI: `clap` (subcommand parsing, derive macros)
- MCP server: `rmcp` (MCP SDK: server handler model, tool routing, stdio transport)
- Error handling: `thiserror` (domain), `anyhow` (binary boundary)
- Async runtime: `tokio` (MCP transport, external service integrations)
- Serialization: `serde` + `serde_json` (MCP models, payloads, config)
- HTTP client: `reqwest` (Zotero web API, other REST integrations)
- Zotero client: `progenitor-client` + `progenitor` (build-time generation from OpenAPI)
- Schema/types: `schemars`, `uuid`, `chrono`, `regress` (generated type support)
- Async streams: `futures` (progenitor paginated/binary response handling)
- Planned vector DB: pinned `qdrant-client` 1.20.0 for the external Qdrant service
- Planned indexing state: SQLx with SQLite, operated only by semantic orchestration
- ZIP: `zip` (canonical OCR cache artifacts)
- Dev: `httpmock` + `regex` (Progenitor-generated httpmock test helpers)
