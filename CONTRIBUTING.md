# Contributing

## Getting Started

```bash
git clone https://github.com/kunzaatko/zotero-mcp.git
cd zotero-mcp
just setup-dev     # creates .env from .env.example + installs pre-commit hooks
just build         # verify the build works
```

Prerequisites:
- Rust stable toolchain (edition 2024)
- [`just`](https://github.com/casey/just) task runner
- [`uv`](https://docs.astral.sh/uv/) (for pre-commit hooks)
- [`cargo-nextest`](https://nexte.st/) (for tests)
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
