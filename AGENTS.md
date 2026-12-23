# Agent Instructions

Laboro is a single Rust binary exposing Zotero research assistant workflows
via MCP tools and a semantic indexing CLI. `index extract|sync|rebuild` turns
the library's PDFs (parsed by a separately run MinerU server) and items into
the Qdrant collections of the configured indexes through OpenAI-compatible
embedding endpoints, and the MCP tool `zotero_semantic_search` queries them
with retrieval profiles. Qdrant is the only index state.
Issues are tracked with **bd** (beads); architectural rules live in
`ARCHITECTURE.md`.

## Build / Test / Lint

```bash
just setup-dev        # first-time setup: .env + pre-commit hooks
just format           # cargo fmt
just build            # cargo build --workspace (debug)
just build-release    # cargo build --workspace --release
just test             # unit, snapshot, read and local write integration tests (no web API writes)
just test-gate        # final gate: every test, including live Zotero web API writes
just clean            # cargo clean
just changelog        # regenerate CHANGELOG.md (requires GITHUB_TOKEN or gh)
just release <level> # cargo-release: patch|minor|major (--dry-run to preview)
just services-up [tier] [concurrency] # Qdrant + MinerU + translation server in one Podman pod (tier `none`: no MinerU)
just translator-image [translators] # translation server from source (LABORO_TRANSLATOR_FROM=source services-up uses it)
just services-ready   # wait for Qdrant /readyz, the translation server and MinerU /v1/health
just services-down    # remove the pod; keeps the Qdrant data and MinerU model volumes
just mineru-serve [tier] [concurrency] # native MinerU in the foreground (Apple GPU on macOS)
just mineru-openapi   # refresh openapi/mineru-api.json from the running MinerU server
just docs             # serve the documentation site (Zensical) with live reload
just docs-build       # build the site into site/ (--strict: fails on broken links)
just docs-gifs        # record the docs GIFs with VHS (needs Zotero, services, Ollama, a reranker)
```

CI gates (must pass before merge):

```bash
cargo fmt -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps
cargo nextest run --workspace --locked --all-features --profile ci
```

Test tiers are nextest profiles (`.config/nextest.toml`):

- `ci`: unit and snapshot tests. This is what GitHub Actions runs.
- `default` (`just test`): adds the read integration tests, which need Zotero running with the seeded test fixtures, and the write integration tests through the local API of that Zotero (`<test>::local_write_integration`), which need a local key stored by `laboro zotero authorize` and are skipped without one.
- `gate` (`just test-gate`): adds the web write subset (`<test>::web_write_integration`) against the live Zotero web API.

The web API answers 403 or 429 when it is called often. Run the `gate` profile only as the final gate before merging or releasing, never in an edit-test loop.

## Toolchain

- Edition: **2024** (see `Cargo.toml`)
- Rust: **stable** (CI uses `dtolnay/rust-toolchain@stable`)
- Minimum Rust version: **1.94** (`rust-version` in `Cargo.toml`). It was set for SQLx 0.9, which is gone; the true floor now is 1.89 (std `File::try_lock`, used by the index lock), with dependencies needing at most 1.89 (zip 9, uuid). Do not lower it without checking CI.
- Formatting: `rustfmt.toml` — `max_width = 120`, stable rustfmt (nightly options commented out, not active)
- Linting: clippy with `-D warnings` (warnings are errors in CI)
- No `rust-toolchain.toml` pinning file — uses installed stable

## Repo Layout

```
src/                         # root crate: binary + lib (test_support re-exports)
src/main.rs                  # thin binary entry point (tracing + laboro::run)
src/lib.rs                   # owns the module tree; narrow test_support module
src/delivery/                # CLI (`cli.rs`) and MCP (`mcp/`) adapters
src/zotero/                  # bounded Zotero capability (local-first reads and writes)
src/config/                  # strict TOML grammar and resolution
src/semantic/                # mineru/{client,document,chunker}, cache, payload,
                             # index (fingerprint/point IDs), embedding, qdrant,
                             # extract, sync, filter, search, lock, usage, usage_log
src/httpmock_client_tests.rs # unit tests with Progenitor-generated httpmock helpers
build.rs, build_support/     # Progenitor clients (Zotero, MinerU) + httpmock helpers; MinerU spec conversion
openapi/                     # Zotero web API and MinerU API OpenAPI specs
tests/                       # laboro-tests workspace member
tests/src/                   # shared test support (fixtures, guards, helpers)
tests/tests/                 # integration tests (integration/{read,write}.rs; need live Zotero)
openspec/                    # OpenSpec changes: design, proposals, specs, tasks
.github/workflows/           # CI: lint (incl. cargo-deny), unit-tests (ci profile), release (dist),
                             # publish-crates, docs (build the site; deploy to GitHub Pages from trunk)
.github/                     # also issue forms, PR template, Dependabot (cargo, actions)
docs/                        # user documentation (Zensical site; includes src/config/sample.toml)
zensical.toml                # documentation site configuration (nav, theme, extensions)
deploy/mineru/Containerfile  # MinerU API server image for the services pod (CPU)
justfile                     # task runner (format, test, build, release, services pod, mineru)
Cargo.toml                   # workspace root + root crate manifest (edition 2024)
tests/Cargo.toml             # tests workspace member manifest
rustfmt.toml                 # rustfmt config (max_width=120)
dist-workspace.toml          # cargo-dist release configuration
release.toml                 # cargo-release configuration (signed tags)
cliff.toml                   # git-cliff changelog template
deny.toml                    # cargo-deny: advisories, licences, sources
.env.example                 # environment variable template (empty placeholder)
```

The root crate exposes a narrow `test_support` module re-exporting the
minimal types the tests workspace member needs. Internal modules are
private. See `ARCHITECTURE.md` for the full system map, module boundaries,
and invariants.

## Architecture Boundaries

See `ARCHITECTURE.md` for the full system map. The rules that directly affect
edits:

- Single binary with `mcp` and `index` commands; both reuse semantic/Zotero
  capability modules. MCP handlers are thin adapters and never call MCP tools
  internally. `mcp` serves stdio or Streamable HTTP; HTTP binds loopback only
  (no authentication yet) and shares one server state across sessions.
- Qdrant is the only index state: points carry `index.level`,
  `index.fingerprint` and `index.parent_hash`, and sync reads state back by
  scrolling each index's collection. There is no database, ledger or job table;
  the embedding cache (`<cache_dir>/embeddings`) is only a cache.
- Sync converges idempotently: per-(attachment, index) fingerprint plus UUIDv5 point IDs
  (`PAYLOAD_VERSION` and `CHUNKER_VERSION` are part of the fingerprint, so bump them
  when payload or chunk output changes). Only unscoped `sync --all` deletes, and
  never on an incomplete or empty listing; large deletions need `--force`.
  `rebuild` replaces its selection in place and recreates a collection only when
  its layout differs; removing points outside the selection then needs `--force`.
- MinerU is an external 4.x API server (`just services-up` runs it with Qdrant
  in a Podman pod, `just mineru-serve` natively); Laboro is an HTTP client of
  `/v1/tasks` and never starts it. Result ZIPs are cached
  unchanged under `<cache_dir>/mineru`.
- One advisory file lock (`<cache_dir>/index.lock`) serialises writing index
  commands; dry runs and the MCP server take none.
- Payload roots are `zotero.parent_item`, `zotero.attachment`, `chunk`, `element`,
  `index`, `links`; the Zotero allowlist, chunker, index and links modules each own
  their part. Payload
  indexes are declared once in `semantic::qdrant::PAYLOAD_INDEXES`.
  Configuration names endpoints (`[embeddings.*]`), vectors (`[vectors.*]`,
  dense or Qdrant-computed BM25), indexes (`[indexes.*]`, one collection each)
  and retrieval profiles (`[retrieval.*]`, with optional `[rerankers.*]`);
  search runs one profile per call.
- Zotero reads are local-first with authenticated web fallback; Zotero writes
  are local-first too (`[zotero].write_backend`, `--write-backend`), choosing the
  backend once before the first write and never switching or retrying through
  the other.
- Model usage is recorded (`index.usage` per point, the caches, the
  append-only `<cache_dir>/usage.jsonl`) and priced at report time; the log is
  never index state and a failed write only warns.
- Secrets are referenced by environment variable name in configuration and are
  never logged or printed.

## Conventions

### Error handling

- Use `anyhow` at the binary boundary: CLI handlers, MCP tool handlers, and
  other user-facing code where context matters more than variant exhaustiveness
- Use `thiserror` for library functions within the application: shared internal
  services, domain logic, and integration layers where callers need to match
  specific error variants
- Never use `.unwrap()` or `.expect()` in non-test code; use `?` with context

### Async policy

- Async lives at external I/O boundaries (MinerU server, Zotero API, embedding
  endpoint, Qdrant client, MCP transport)
- The domain core (chunking, fingerprints, payload construction)
  stays synchronous — do not introduce `async` into domain logic
- MinerU is only an HTTP client of an externally run server; do not start or
  supervise it, or add fallback providers, without an approved architecture
  change
- Do not add a local state database; index state lives in Qdrant. Isolate
  blocking work (file I/O, the ZIP cache) from async contexts with
  `spawn_blocking` when calling from async

### Trait discipline

- Use traits only where you need polymorphism, a test seam, or an extension
  point — not as a default abstraction strategy
- Prefer concrete types in the domain core; abstract only when there is a real
  substitution need (e.g. an external-service client)
- If a trait is meant to be used as a trait object (`dyn Trait`), make it
  object-safe intentionally and document that intent
- Do not create trait hierarchies; prefer small, focused traits with one clear
  responsibility
- There are no single-implementation traits: chunking, the MinerU client and
  the Qdrant store are concrete types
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
the `laboro-tests` member (`tests/tests/integration/read.rs`,
`tests/tests/integration/write.rs`; they require a live Zotero instance and API key). General guidance for adding new tests:

- Unit tests live in the same file as the code they test (`#[cfg(test)] mod tests`)
- Integration tests live in `tests/tests/` in the tests workspace member
- Prefer focused tests that exercise a single behavior; run targeted tests first
- Tests exercise logic and runs, not constants or policies: do not assert default values,
  constant lists, help or description wording, or what a surface must not contain. Such
  rules belong in the OpenSpec specs
- Use snapshots (`insta`) for stable serialized outputs (Qdrant payloads, chunk output,
  MCP tool surface) where appropriate
- Where a trait seam exists it should have a test double; prefer httpmock or
  pure functions for external services
- Run `just test` while working; run `cargo nextest run <test_name>` for
  targeted runs. Run `just test-gate`, which includes the web API writes, once
  before claiming completion of work that touches Zotero reads or writes.

## Links

- `ARCHITECTURE.md` — system map, module boundaries, invariants, change guide
- `CONTRIBUTING.md` — contributor workflow, PR rules, release process
- `docs/` — user documentation, published at <https://kunzaatko.github.io/laboro/>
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
