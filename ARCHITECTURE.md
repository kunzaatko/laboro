# Architecture

ZoteroMCP is a single Rust binary that exposes Zotero research assistant
workflows via MCP tools and a semantic RAG indexing pipeline. It integrates
Zotero (local + web API), MinerU (external OCR service), Qdrant (vector
search), and SQLite (indexing-state ledger).

## End-to-End Pipeline

```
Zotero API → ingest/normalize → OCR (MinerU) → chunk → SQLite state
                                                           ↓
                                            Qdrant upsert (deterministic IDs)
                                                           ↓
                                        MCP query → semantic search → results
```

- **Ingest**: Zotero items are fetched, attachments identified, content sourced
  (MinerU Markdown preferred → Zotero full-text → metadata-only fallback)
- **OCR**: MinerU processes attachments into canonical Markdown; sync and async
  transport modes normalize to the same domain output
- **Chunk**: normalized Markdown is chunked with deterministic chunk identities
- **State**: SQLite ledger records what has been indexed, Zotero version, and
  provenance for invalidation decisions
- **Upsert**: chunks with embeddings are upserted to Qdrant using deterministic
  point IDs derived from chunk identity
- **Query**: MCP tools query Qdrant for semantic retrieval; Zotero-native search
  is a separate path using the Zotero local API

## Top-Level Shape

Single binary with two CLI subcommands, organized as a Cargo workspace with
a root crate (`zotero-mcp`) and a tests member (`zotero-mcp-tests` at
`tests/`):

- `mcp` — serves the MCP server (HTTP transport, internal by default)
- `index` — manages the RAG index; exposes `add` and `sync` subcommands

```
zotero-mcp
├── mcp                    # serves MCP tools (thin handlers over shared services)
├── index add              # index items by --collection | --item | --all
└── index sync             # resync local index-state ledger
```

Both subcommands **must** reuse shared internal service layers — they are thin
adapters over the same services, never calling MCP tools internally.

### Workspace structure

```
zotero-mcp (root crate)
├── src/                   # main crate: binary + lib (test_support re-exports)
├── tests/                 # zotero-mcp-tests workspace member
│   ├── src/
│   │   ├── lib.rs         # shared test support (fixtures, guards)
│   │   ├── support.rs     # bootstrap/sync/cleanup helpers
│   │   └── write_guard.rs # RAII write-fixture guard
│   └── tests/
│       ├── read_integration.rs    # read-path integration tests
│       └── write_integration.rs   # write-path integration tests
├── openapi/               # Zotero web API OpenAPI spec (Progenitor input)
└── build.rs               # Progenitor client + httpmock helper generation
```

The tests workspace member depends on the root crate via a path dependency
and accesses a narrow `test_support` module that re-exports the minimal types
needed for fixture management and integration tests. Internal module
structure is not exposed — the tests member imports from `test_support`
rather than from internal modules directly.

## Module Map

Intended module layout (not yet implemented — `src/main.rs` is a placeholder).
Each module owns a concern and must not know about modules it does not depend
on:

| Module | Owns | Must not know about |
|---|---|---|
| `cli` | argument parsing, subcommand dispatch | service implementation details |
| `mcp_server` | MCP tool surface, request/response models | Zotero/Qdrant/MinerU internals |
| `indexer` | indexing pipeline orchestration | MCP tool surface |
| `ingest` | Zotero item fetching, content source selection | OCR transport, chunking strategy |
| `ocr` | MinerU integration, OCR cache, normalized output | Qdrant, MCP |
| `chunking` | chunk identity derivation, chunker trait | OCR, Qdrant, Zotero |
| `storage` | SQLite indexing-state ledger, schema versioning | OCR, Qdrant, MCP |
| `retrieval` | Qdrant collection contract, query, payload model | OCR, Zotero CRUD |
| `integrations` | Zotero client, Qdrant client, MinerU client | domain logic |

## Layering

```
CLI / MCP handlers (thin adapters, anyhow errors)
        ↓
Shared service layer (domain logic, thiserror errors)
        ↓
Integration layer (Zotero / Qdrant / MinerU / SQLite clients)
```

- **CLI / MCP handlers**: user-facing; `anyhow` errors; adapt shared services to
  the CLI or MCP tool surface
- **Shared service layer**: domain logic (ingest, OCR orchestration, chunking,
  state management, retrieval); `thiserror` errors; reused by both `mcp` and
  `index`
- **Integration layer**: HTTP clients for external services; normalizes
  transport concerns (sync/async) to domain output

## Internal Architecture Rules

- Keep MCP handlers thin; they adapt shared services to the MCP tool surface
- Keep Zotero read/write logic in shared internal services reused by both MCP
  and indexing
- Treat MinerU as an external service behind a Rust integration layer
- Normalize sync and async MinerU flows to the same domain output path
- Use deterministic chunk identities
- Derive Qdrant point IDs deterministically from chunk identity
- Metadata-only Zotero changes should trigger payload resync without
  invalidating OCR cache when attachment bytes and OCR processing identity are
  unchanged

## Abstraction Rules

**Use traits for runtime behavior seams only:**
- OCR pipeline backends
- chunkers
- storage/service adapters

**Use concrete structs/enums for shared data contracts:**
- provenance
- normalized OCR outputs
- SQLite indexing-state records
- Qdrant payloads
- MCP request/response models

### Trait discipline

- Use traits only where you need polymorphism, a test seam, or an extension
  point — not as a default abstraction strategy ([Rust API Guidelines — Flexibility](https://rust-lang.github.io/api-guidelines/flexibility.html))
- Prefer concrete types in the domain core; abstract only when there is a real
  substitution need
- If a trait is meant to be used as a trait object (`dyn Trait`), make it
  object-safe intentionally and document that intent
- Do not create trait hierarchies; prefer small, focused traits
- Trait seams (OCR backend, chunker, storage adapter) exist primarily to enable
  test doubles — that is the dominant justification, not speculative extensibility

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

- Async lives at the external service integration boundary (MinerU HTTP, Qdrant,
  Zotero API, MCP transport)
- The domain core (chunking, provenance, SQLite state, payload construction)
  stays synchronous — do not introduce `async` into domain logic
- Normalize sync and async MinerU flows to the same domain output path — the
  caller should not care which transport mode was used
  ([Tokio: Bridging with sync code](https://tokio.rs/tokio/topics/bridging))
- Isolate blocking work (SQLite writes, file I/O) from async contexts; use
  `spawn_blocking` when calling from async

## Build, Test, Release

- Single binary: `cargo build --workspace` / `just build`
- Lint: `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`
- Format: `cargo fmt` / `just format` (config: `rustfmt.toml`, `max_width=120`)
- Test: `just test` (runs `cargo nextest run --workspace --no-fail-fast`)
- Release: `just release <patch|minor|major>` (cargo-release + cargo-dist, signed
  tags, git-cliff changelog)
- Edition: 2024, stable Rust toolchain
- No feature flags; workspace with root crate + tests member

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

1. MCP handlers are thin adapters — shared services own the logic
2. Each subcommand reuses the same service layer; no cross-calls through MCP tools
3. Zotero reads go through the local API; writes go through the web API
4. Chunk identities are deterministic — Qdrant point IDs are derived from them
5. OCR cache invalidation is distinct from metadata-only payload resync
6. Provenance serves invalidation/synchronization decisions, not artifact paths
7. SQLite indexing-state ledger is the source of truth for "what is indexed"
8. Semantic search (Qdrant) and Zotero-native search are separate paths

## Change Guide

### Add a new MCP tool

1. Define the tool's request/response as **concrete structs** (not traits)
2. Implement the logic in a **shared service** (not in the MCP handler)
3. Add a **thin MCP handler** that adapts the service to the tool surface
4. The `index` subcommand should be able to reuse the same service without
   going through MCP

### Add a new Zotero field to the Qdrant payload

1. Map the field in the **ingest** module
2. Add it to the **payload model** (concrete struct) in `retrieval`
3. Add it to the **Qdrant collection contract** (payload + indexed fields)
4. Update the **SQLite indexing-state** if it affects invalidation logic
5. Metadata-only changes to this field should trigger payload resync without
   OCR cache invalidation

### Add a new OCR backend

1. Implement the **OCR backend trait** (runtime behavior seam)
2. Normalize the backend's output to the **shared `OcrOutput` contract**
  (concrete struct) — the domain must not see backend-specific types
3. Add a **sync and async transport** if applicable; both must produce the same
  domain output

### Add a new chunking strategy

1. Implement the **`Chunker` trait** (runtime behavior seam)
2. Ensure chunk identities are **deterministic** and derived from normalized
  Markdown chunk-location values
3. Qdrant point IDs are derived from chunk identity — do not change the
  derivation scheme without a migration plan

### Change the Zotero read routing

1. Reads use the **local Zotero API**; only change this if the local API is
  unavailable
2. Write paths use the **web API** and must never route through local even if
  local is reachable
3. Document the routing decision in the relevant OpenSpec change

## V1 MCP Tool Catalog

The MCP server exposes nine domain-level tools for the active
configured Zotero library:

### Read tools (local API)
- `zotero_search_items` — search items by query with filters, sort, pagination
- `zotero_get_items` — get items by key with optional expansions (notes, attachments, tags, relations, fulltext)
- `zotero_list_collections` — list collections with scope and pagination
- `zotero_list_tags` — list tags with filters and pagination
- `zotero_get_attachment_content` — get attachment content (metadata, fulltext, file reference, page text)

### Semantic retrieval tool (Qdrant)
- `zotero_semantic_search` — query the configured static semantic profile with optional typed filters and configured-default result count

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
- domain result data (items, collections, tags, attachment, or results)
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
- Vector DB: `qdrant-client` (semantic retrieval)
- SQLite: `rusqlite` (indexing-state ledger, bundled)
- ZIP: `zip` (canonical OCR cache artifacts)
- Dev: `httpmock` + `regex` (Progenitor-generated httpmock test helpers)
