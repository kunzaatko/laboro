# Agent Instructions

ZoteroMCP is a single Rust binary exposing Zotero research assistant workflows
via MCP tools and a semantic indexing CLI. It provides
extraction-stage execution and add/sync dry-run planning. Internal Qdrant
collection-schema reconciliation is implemented;
embedding, point/vector writes, and retrieval remain unavailable.
Issues are tracked with **bd** (beads); architectural rules live in
`ARCHITECTURE.md`.

## Build / Test / Lint

```bash
just setup-dev        # first-time setup: .env + pre-commit hooks
just format           # cargo fmt
just build            # cargo build --workspace (debug)
just build-release    # cargo build --workspace --release
just test             # cargo nextest run --workspace --no-fail-fast
just clean            # cargo clean
just changelog        # regenerate CHANGELOG.md (requires GITHUB_TOKEN or gh)
just release <level> # cargo-release: patch|minor|major (--dry-run to preview)
```

CI gates (must pass before merge):

```bash
cargo fmt -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps
cargo nextest run --workspace --locked --all-features
```

## Toolchain

- Edition: **2024** (see `Cargo.toml`)
- Rust: **stable** (CI uses `dtolnay/rust-toolchain@stable`)
- Minimum Rust version: **1.94** (required by the approved SQLx 0.9 dependency)
- Formatting: `rustfmt.toml` — `max_width = 120`, stable rustfmt (nightly options commented out, not active)
- Linting: clippy with `-D warnings` (warnings are errors in CI)
- No `rust-toolchain.toml` pinning file — uses installed stable

## Repo Layout

```
src/                         # root crate: binary + lib (test_support re-exports)
src/main.rs                  # thin binary entry point (tracing + zotero_mcp::run)
src/lib.rs                   # owns the module tree; narrow test_support module
src/delivery/                # current CLI and MCP adapters
src/zotero/                  # bounded Zotero capability (local reads, web writes)
src/semantic/                # one semantic capability bundle: extraction,
                             # provider documents/chunkers, cache, state,
                             # orchestration, and planned vectors/retrieval
src/httpmock_client_tests.rs # unit tests with Progenitor-generated httpmock helpers
build.rs                     # Progenitor client + httpmock helper generation
openapi/                     # Zotero web API OpenAPI spec
tests/                       # zotero-mcp-tests workspace member
tests/src/                   # shared test support (fixtures, guards, helpers)
tests/tests/                 # integration tests (integration/{read,write}.rs; need live Zotero)
openspec/                    # OpenSpec changes: design, proposals, specs, tasks
.github/workflows/           # CI: lint, unit-tests, integration-tests, release
justfile                     # task runner (format, test, build, release)
Cargo.toml                   # workspace root + root crate manifest (edition 2024)
tests/Cargo.toml             # tests workspace member manifest
rustfmt.toml                 # rustfmt config (max_width=120)
dist-workspace.toml          # cargo-dist release configuration
release.toml                 # cargo-release configuration (signed tags)
cliff.toml                   # git-cliff changelog template
.env.example                 # environment variable template (empty placeholder)
```

The root crate exposes a narrow `test_support` module re-exporting the
minimal types the tests workspace member needs. Internal modules are
private. See `ARCHITECTURE.md` for the full system map, module boundaries,
and invariants.

## Architecture Boundaries

See `ARCHITECTURE.md` for the full system map. The rules that directly affect
edits:

- Single binary with current `mcp` and `index` commands; both reuse
  semantic/Zotero capability modules. MCP handlers are thin adapters and never
  call MCP tools internally.
- Traits are for runtime behavior seams only (extraction backends, chunkers,
  focused payload-part providers, storage/service adapters); shared data contracts are concrete structs/enums
- Zotero reads are local-first with authenticated web fallback; Zotero writes use the web API (hybrid routing)
- MinerU is the only V1 semantic indexing provider: it is a one-shot local
  `uvx` provider behind a Rust process boundary. There is no full-text or
  metadata-only provider, HTTP/session supervision, or fallback provider
- Providers own their documents and chunk payloads; planned Qdrant IDs use
  library-scoped UUIDv5 `PointIdentityInputs`.
- The `semantic` capability owns orchestration and SQLx state. The orchestrator
  alone operates the ledger. Qdrant collection-schema reconciliation uses
  concrete plans and confirmations without ledger access in the adapter; it is
  not wired into production add/sync yet. Future embedding and point execution
  use the approved `VectorSyncPlan`/`ConfirmedVectorSync` boundary and
  collection-scoped jobs; retrieval remains unavailable.
- Phase-5 `index extract` retains validated MinerU bundles and extraction-stage
  state only; it does not chunk or write vectors. Add/sync dry-runs inspect
  source metadata, cache, and ledger; non-empty non-dry vector work is explicitly
  unavailable. Empty sync is ledger-first and must not create state.
- V1 permits one writable process per ledger, while read-only planning may be
  concurrent. Writable state holds an OS writer guard until graceful SQLite
  close; read-only planning neither acquires it nor performs recovery. The
  guard is not a SQLite transaction held across external awaits.
- Provider payload versions and index declarations belong to payload providers.
  Adding a named vector marks existing collection-scoped targets stale for
  that vector and guides `index sync` without blocking current work
- Pending/retryable immutable jobs may temporarily snapshot complete payloads
  and inputs for replay; steady-state ledger rows must not duplicate payloads

## Conventions

### Error handling

- Use `anyhow` at the binary boundary: CLI handlers, MCP tool handlers, and
  other user-facing code where context matters more than variant exhaustiveness
- Use `thiserror` for library functions within the application: shared internal
  services, domain logic, and integration layers where callers need to match
  specific error variants
- Never use `.unwrap()` or `.expect()` in non-test code; use `?` with context

### Async policy

- Async lives at external I/O boundaries (MinerU child process, Zotero API, MCP
  transport, and planned Qdrant client)
- The domain core (chunking, provenance, SQLx state contracts, payload construction)
  stays synchronous — do not introduce `async` into domain logic
- MinerU V1 has one CLI transport; do not add HTTP/session lifecycle or fallback
  behavior without an approved architecture change
- SQLx is the SQLite state adapter; do not introduce an embedded synchronous
  SQLite client or add state responsibilities outside the semantic capability.
  Isolate other blocking work (file
  I/O) from async contexts with `spawn_blocking` when calling from async

### Trait discipline

- Use traits only where you need polymorphism, a test seam, or an extension
  point — not as a default abstraction strategy
- Prefer concrete types in the domain core; abstract only when there is a real
  substitution need (e.g. OCR backend, chunker, storage adapter)
- If a trait is meant to be used as a trait object (`dyn Trait`), make it
  object-safe intentionally and document that intent
- Do not create trait hierarchies; prefer small, focused traits with one clear
  responsibility
- `PayloadPartProvider` is an intentional small object-safe seam for composing built-in Zotero and provider/chunker payload roots; it is not a plugin registry and must not expose Qdrant client access
- Reference: [Rust API Guidelines — Flexibility](https://rust-lang.github.io/api-guidelines/flexibility.html)

### Module visibility

- Default to private modules; use `pub(crate)` for internal boundaries
- Keep the public API intentionally small — internal implementation details
  should not leak
- Prefer `pub(crate)` over `pub` unless a module is a genuine API boundary
  (MCP tool surface, CLI public options)
- Reference: [Rust API Guidelines — Documentation](https://rust-lang.github.io/api-guidelines/documentation.html)

## Constraints / Forbidden Actions

- **No new dependencies without justification** — add a crate only if it
  provides significant value over a small amount of hand-written code; document
  the rationale in the commit or PR
- **No `unwrap()`/`panic!()` in non-test code** — use `?` with context
- **Keep diffs minimal** — fix the root cause; don't refactor unrelated code in
  the same change
- **Prefer deletion over addition** — reuse existing patterns and helpers before
  introducing new ones; do not duplicate logic
- **Do not create throwaway example or demo files** — if you need to test
  something, do it inline or in a test
- **Do not introduce async into the domain core** — see async policy above
- **Do not bypass OpenSpec** — changes to architecture, specs, or capabilities
  go through OpenSpec change artifacts, not ad-hoc code
- **Run all quality gates before claiming completion** — `just format`, clippy,
  and tests must pass

## Testing Strategy

The workspace has unit tests (in-crate `#[cfg(test)] mod tests`), httpmock-based
client unit tests (`src/httpmock_client_tests.rs`), and integration tests in
the `zotero-mcp-tests` member (`tests/tests/integration/read.rs`,
`tests/tests/integration/write.rs`; they require a live Zotero instance and API key). General guidance for adding new tests:

- Unit tests live in the same file as the code they test (`#[cfg(test)] mod tests`)
- Integration tests live in `tests/tests/` in the tests workspace member
- Prefer focused tests that exercise a single behavior; run targeted tests first
- Use snapshots (`insta`) for stable serialized outputs (Qdrant payloads, OCR
  normalized output, provenance models) where appropriate
- Trait seams (OCR backend, chunker, storage adapter) should have test doubles
  — that is the primary reason they are traits
- Run `just test` for the full suite; run `cargo nextest run <test_name>` for
  targeted runs

## Links

- `ARCHITECTURE.md` — system map, module boundaries, invariants, change guide
- `CONTRIBUTING.md` — contributor workflow, PR rules, release process
- `openspec/` — active OpenSpec changes (design, specs, tasks)
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- [Tokio: Bridging with sync code](https://tokio.rs/tokio/topics/bridging)
- [thiserror](https://docs.rs/thiserror/latest/thiserror/) ·
  [anyhow](https://docs.rs/anyhow/latest/anyhow/)

---

<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:970c3bf2 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for ALL task tracking — do NOT use TodoWrite, TaskCreate, or markdown TODO lists
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd remember` for persistent knowledge

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   bd dolt push
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->
