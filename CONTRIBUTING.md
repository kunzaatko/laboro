# Contributing

## Getting Started

See the [README](README.md) for user-facing MCP and `index` command examples and
the current extraction/planning boundary.

```bash
git clone https://github.com/kunzaatko/zotero-mcp.git
cd zotero-mcp
just setup-dev     # creates .env from .env.example + installs pre-commit hooks
just build         # verify the build works
```

Prerequisites:
- Rust stable toolchain, minimum 1.94 (edition 2024)
- [`just`](https://github.com/casey/just) task runner
- [`uv`](https://docs.astral.sh/uv/) (pre-commit hooks and the developer-only
  `refresh-zotero-schema` helper script)
- [`cargo-nextest`](https://nexte.st/) (for tests)
- Podman, only if using the optional local Qdrant service and native schema smoke
  test (see [Local Qdrant schema smoke test](#local-qdrant-schema-smoke-test))
- [`git-cliff`](https://git-cliff.org/) (for changelog, release only)
- [`cargo-release`](https://github.com/crate-ci/cargo-release) (release only)

## Development Workflow

### Before writing code

1. Check for an active OpenSpec change under `openspec/changes/` — architecture
   and capability changes go through OpenSpec proposals, not ad-hoc code
2. Read `ARCHITECTURE.md` for module boundaries and invariants
3. Read `AGENTS.md` for conventions, constraints, and build/test commands

### Quality gates

All changes must pass:

```bash
cargo fmt -- --check
cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps
cargo nextest run --workspace --locked --all-features
```

Or via just:

```bash
just format   # applies formatting
just test     # runs all tests across the workspace
```

### Running tests

The project is a Cargo workspace with a root crate (`zotero-mcp`) and a tests
member (`zotero-mcp-tests` at `tests/`). Use the `just` recipes for focused
test execution:

```bash
just test                       # all tests (workspace)
just test-unit                  # unit tests only (main crate, fast)
just test-integration-read      # read integration tests
just test-integration-write     # write integration tests
just test-integration           # all integration tests
```

### Maintaining generated schemas

Build-time generators consume checked-in schema inputs and write generated Rust
to Cargo's `OUT_DIR`. A normal build does not contact Zotero to fetch a
catalog. The API catalog snapshot, its provenance, and the curated payload
allowlist live under `schemas/zotero/`; see
[`schemas/zotero/README.md`](schemas/zotero/README.md) for their roles and
refresh/review steps.

To intentionally refresh the Zotero snapshot, use the developer-only recipe:

```bash
just refresh-zotero-schema
```

This command requires `uv` (the helper is a PEP 723 inline-script-metadata
script with no third-party dependencies) and network access to the official
Zotero API; it does not need a separate Python install. Review both changed
snapshot files and their SHA-256/version/ETag provenance together. A catalog
update does not expand the payload allowlist: edit `payload-overlay.json` only
for an explicitly reviewed field-scope change, then review the generated
contract/test diffs. Never accept new catalog fields as automatic payload
additions.

The refresh helper's isolated tests can be run without a live Zotero library or
the public catalog:

```bash
./scripts/tests/test_refresh_zotero_schema.py -q
# or, equivalently:
uv run --script scripts/tests/test_refresh_zotero_schema.py -q
```

Review the resulting build and test changes with the usual quality gates. MinerU
schemas are also checked-in inputs: build-time composition applies optional
nullable bbox compatibility in memory and leaves the inferred schema files
unchanged. Do not edit generated files under `OUT_DIR` or infer content labels
from guessed modalities; accessors collect the actual nested source
discriminators defined by the composed schema.

#### Integration tests

Integration tests require a running Zotero instance. They fail clearly with an
actionable message when prerequisites are missing.

**Read integration tests** use seeded fixtures managed by the
`zotero-mcp-test-helper` binary:

```bash
just test-integration-read-bootstrap   # sync fixtures before tests
just test-integration-read             # run read integration tests
just test-integration-read-cleanup     # remove fixtures after tests
```

**Write integration tests** are self-sustained — each test creates its own
collections and items with a unique prefix (process ID + timestamp) and
cleans up via a `WriteFixtureGuard` that supports explicit cleanup (failures
surface as test errors) with an RAII fallback for unexpected exits.

### Local Qdrant schema smoke test

The optional native schema smoke test talks to a local Qdrant 1.19.0 service
using the pinned `qdrant-client` 1.20.0. It is ignored in normal test runs,
does not start a service automatically, and exercises collection-schema
operations only: it creates a uniquely named collection and removes that
collection afterward. It does not create points or run embeddings.

Start the Podman service and wait for its REST readiness endpoint:

```bash
just qdrant-start
just qdrant-ready
```

The service publishes REST at `127.0.0.1:6333` and gRPC at
`127.0.0.1:6334`. It stores data in the named volume
`zotero-mcp-qdrant-data`. `just qdrant-start` refuses to replace an existing
container named `zotero-mcp-qdrant`; `just qdrant-stop` stops and removes only
that disposable container and preserves the volume.

Run only the explicitly ignored schema test by opting in and setting its gRPC
endpoint:

```bash
QDRANT_GRPC_URL=http://127.0.0.1:6334 cargo nextest run --locked --all-features --run-ignored ignored-only -E 'test(local_qdrant_schema_roundtrip)'
```

Stop and remove the container when finished; the named data volume remains:

```bash
just qdrant-stop
```

The smoke test is separate from application workflows. The internal Qdrant
schema adapter is not yet composed into production `index add` or `index sync`,
and the existing non-dry vector-work guard remains active.

### Pre-commit hooks

Pre-commit hooks run automatically on commit:
- trailing whitespace, EOF newlines, line endings (LF)
- YAML/TOML/JSON validation
- `ruff` (Python), `shfmt` (shell), `taplo` (TOML), `yamlfmt`
- `just --fmt` (justfile formatting)
- `cargo dist generate` (dist-workspace.toml consistency)
- `cargo generate-lockfile` (lockfile presence check)
- `ripsecrets` (secret scanning, on pre-push)

To install hooks: `just setup-dev` or `pre-commit install-hooks`.

## Pull Request Process

1. **Keep diffs minimal** — fix the root cause; don't refactor unrelated code
2. **No new dependencies without justification** — document the rationale in the
   PR description
3. **Prefer deletion over addition** — reuse existing patterns before
   introducing new ones
4. **Run all quality gates** before requesting review
5. **Reference the OpenSpec change** if the PR implements a spec'd capability
6. **Add or update tests** for changed behavior — integration tests preferred
   for end-to-end flows, unit tests for domain logic

## Release Process

Releases are automated via `cargo-release` + `cargo-dist`:

```bash
just changelog              # regenerate CHANGELOG.md (requires GITHUB_TOKEN or gh auth)
just release patch          # patch|minor|major; use --dry-run to preview
```

The release process:
1. `git-cliff` generates the changelog (pre-release hook)
2. `cargo-release` bumps the version, creates a signed tag, and pushes
3. `cargo-dist` builds release artifacts and publishes to GitHub Releases +
   Homebrew tap (via `.github/workflows/v-release.yml`)
4. `CHANGELOG.md` must exist and be non-empty before tagging

Signed tags are enabled (`release.toml`: `sign-commit = true`, `sign-tag = true`).

## Issue Tracking

This project uses **bd (beads)** for issue tracking:

```bash
bd ready              # find available work
bd show <id>          # view issue details
bd update <id> --claim  # claim work
bd close <id>         # complete work
```

Run `bd prime` for full workflow context. See
[SYNC_CONCEPTS.md](https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md)
for the beads sync model.
