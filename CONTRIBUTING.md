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
- Rust stable toolchain, minimum 1.94 (edition 2024; required by SQLx 0.9)
- [`just`](https://github.com/casey/just) task runner
- [`uv`](https://docs.astral.sh/uv/) (pre-commit hooks and the developer-only
  `refresh-zotero-schema` / `prepare-state-queries` helper scripts)
- [`cargo-nextest`](https://nexte.st/) (for tests)
- [`cargo-sqlx`](https://github.com/launchbadge/sqlx/tree/main/sqlx-cli) 0.9.0,
  installed pinned (see [SQLx offline query metadata](#sqlx-offline-query-metadata))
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

### SQLx offline query metadata

The indexing-state adapter uses checked SQLx macros (`query!`/`query_as!`).
Their compile-time verification reads the committed metadata in `.sqlx/`. The
repository Cargo config sets `SQLX_OFFLINE=true` by default, so a normal build
uses the committed metadata and needs no database, credentials, or network. The
`.sqlx/` metadata is regenerated only by an explicit developer action.

Install the pinned CLI once (it is never installed automatically):

```bash
cargo install sqlx-cli --version 0.9.0 --no-default-features --features sqlite --locked
```

After changing a checked query, a query shape, or a migration, regenerate the
metadata and commit the resulting `.sqlx/` diff together with the code:

```bash
just prepare-state-queries   # regenerate .sqlx/ (bootstraps it if missing)
just check-state-queries     # verify .sqlx/ is current without changing it
```

Both recipes run `scripts/prepare_state_queries.py` through `uv` (PEP 723, no
third-party Python dependencies). The helper creates an ephemeral SQLite
database in a temporary directory, runs the committed `migrations/` into it,
and drives `cargo sqlx prepare --workspace` with `--all-targets --all-features
--locked`. It overrides `DATABASE_URL` and sets `SQLX_OFFLINE=false` only for
its own child processes, passes `--no-dotenv`, never reads or writes `.env`, and
removes the temporary database afterwards. `--check` fails when `.sqlx/` is
missing or stale; it never creates or repairs metadata.

When a migration or query change is expected, a normal build fails on
missing/stale offline metadata rather than falling back to runtime-only
queries. The helper's isolated tests need no database, CLI, or network:

```bash
./scripts/tests/test_prepare_state_queries.py -q
# or, equivalently:
uv run --script scripts/tests/test_prepare_state_queries.py -q
```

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
