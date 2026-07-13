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

Single binary, single crate (not a workspace). Two CLI subcommands:

- `mcp` — serves the MCP server (HTTP transport, internal by default)
- `index` — manages the RAG index; exposes `add` and `sync` subcommands

```
zotero-mcp-server
├── mcp                    # serves MCP tools (thin handlers over shared services)
├── index add              # index items by --collection | --item | --all
└── index sync             # resync local index-state ledger
```

Both subcommands **must** reuse shared internal service layers — they are thin
adapters over the same services, never calling MCP tools internally.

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

- Single binary: `cargo build` / `just build`
- Lint: `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`
- Format: `cargo fmt` / `just format` (config: `rustfmt.toml`, `max_width=120`)
- Test: `cargo nextest run --locked --all-features` + `cargo test --locked --all-features --doc`
- Release: `just release <patch|minor|major>` (cargo-release + cargo-dist, signed
  tags, git-cliff changelog)
- Edition: 2024, stable Rust toolchain
- No feature flags; no workspace; single crate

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

## Dependencies

The crate currently has no dependencies. As they are added, each must be
justified in its commit. Expected core dependencies based on the OpenSpec
specs:

- CLI: `clap` (subcommand parsing, completions)
- MCP server: MCP SDK (HTTP transport, internal by default)
- Zotero: HTTP client + API client generation from OpenAPI
- MinerU: HTTP client (generated from OpenAPI) + ZIP handling
- Qdrant: Qdrant client + embedding model (application-managed vectors)
- SQLite: `rusqlite` or equivalent (indexing-state ledger)
- OCR cache: canonical ZIP artifacts in OS cache directory
- Error handling: `thiserror` (domain), `anyhow` (binary boundary)
- Release: `cargo-dist` + `cargo-release` + `git-cliff`
