# Contributing

## Getting Started

See the [documentation](https://kunzaatko.github.io/laboro/) for installation,
the services (Qdrant, MinerU, Ollama), configuration and the `index` commands.

```bash
git clone https://github.com/kunzaatko/laboro.git
cd laboro
just setup-dev     # creates .env from .env.example + installs pre-commit hooks
just build         # verify the build works
```

Prerequisites:
- Rust stable toolchain, minimum 1.94 as declared in `Cargo.toml` (edition 2024)
- [`just`](https://github.com/casey/just) task runner
- [`uv`](https://docs.astral.sh/uv/) (pre-commit hooks)
- [`cargo-nextest`](https://nexte.st/) (for tests)
- Podman, only if using the optional local services pod (see
  [Local services](#local-services))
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
cargo nextest run --workspace --locked --all-features --profile ci
```

Or via just:

```bash
just format      # applies formatting
just test        # unit, snapshot, read and local write integration tests
just test-gate   # final gate: also the web write subset against the live web API
```

Tests come in three tiers, which are nextest profiles in `.config/nextest.toml`:

| Profile | Runs | Needs | Used by |
|---|---|---|---|
| `ci` | unit and snapshot tests | nothing | GitHub Actions |
| `default` | adds the read integration tests and the write integration tests through the local API | Zotero 10 running on the test profile with the seeded test fixtures; for the writes, a stored local key (`laboro zotero authorize`), without which they are skipped | `just test` |
| `gate` | adds the web write subset (create, patch, conflict, upload, trash) | a `ZOTERO_API_KEY` for the test library | `just test-gate`, once before merging or releasing |

The local write tests have no rate limit and belong in the edit-test loop. The
Zotero web API answers 403 or 429 when it is called often, so don't run the web
write subset in an edit-test loop.

### Running tests

The project is a Cargo workspace with a root crate (`laboro`) and a tests
member (`laboro-tests` at `tests/`). Use the `just` recipes for focused
test execution:

```bash
just test                       # unit, snapshot, read and local write integration tests
just test-gate                  # everything, including live web API writes
just test-unit                  # unit tests only (main crate, fast)
just snapshots                  # review how one paper is chunked, enriched and embedded
just test-integration-read      # read integration tests
just test-integration-write     # write integration tests through the local API
just test-integration-write-web # the web write subset (gate profile)
just test-integration           # all integration tests (gate profile)
```

### Maintaining generated schemas

The Zotero SDK is generated at build time from `openapi/zotero-web-api.json`
alone; a normal build never contacts Zotero. Fields that MCP read tools need are
declared directly in that document. Generated Rust is written to Cargo's
`OUT_DIR`.

Review the resulting build and test changes with the usual quality gates. Do not
edit generated files under `OUT_DIR`. MinerU output is parsed by hand-written
serde types (`src/semantic/mineru/document.rs`); there is no schema generation
for it.

#### Integration tests

Integration tests require a running Zotero instance. They fail clearly with an
actionable message when prerequisites are missing.

**Read integration tests** use seeded fixtures managed by the
`laboro-test-helper` binary:

```bash
just test-integration-read-bootstrap   # sync fixtures before tests
just test-integration-read             # run read integration tests
just test-integration-read-cleanup     # remove fixtures after tests
```

**Write integration tests** are self-sustained — each test creates its own
collections and items with a unique prefix (process ID + timestamp) and
cleans up via a `WriteFixtureGuard` that supports explicit cleanup (failures
surface as test errors) with an RAII fallback for unexpected exits. Each test
body runs through the local API (`<test>::local_write_integration`, the
`default` profile), and a subset also through the web API
(`<test>::web_write_integration`, `gate` only). The local tests write to the
library of the running Zotero (use a test profile) with the key stored for its
server ID; run `laboro zotero authorize` once on the test profile and choose
**Always Allow**. Without a stored key they are skipped with a message; they
never show Zotero's authorization dialog themselves.

### Local services

`just services-up [tier]` runs the pinned Qdrant and MinerU API server in one
Podman pod named `laboro`, publishing only on loopback: Qdrant REST at
`127.0.0.1:6333`, gRPC at `127.0.0.1:6334`, MinerU at `127.0.0.1:8000`.
`just services-ready` waits for Qdrant's `/readyz` and MinerU's `/v1/health`,
`just services-logs [qdrant|mineru]` follows the logs, and `just services-down`
removes the pod. The volumes `laboro-qdrant-data` (Qdrant storage) and
`laboro-mineru-models` (MinerU models) are never deleted by these recipes.
`services-up` refuses to replace an existing pod; to change the tier, run
`services-down` first.

MinerU publishes no CPU image, so `just mineru-image` builds one from
`deploy/mineru/Containerfile` (Python 3.12 slim with the pinned `mineru`); the
first `services-up` builds it when it is missing. In the container MinerU runs
on CPU (ONNX Runtime and llama.cpp). On macOS a container cannot use the Apple
GPU: run `just services-up none` (Qdrant only) and `just mineru-serve [tier]`,
which runs the pinned server natively in the foreground through `uvx`;
`just mineru-ready` checks either server's health endpoint. On Linux with an
NVIDIA GPU, build with `just mineru-image '[torch]'` and set
`MINERU_PODMAN_ARGS` (see the `justfile`). Laboro only talks to these services
over HTTP and gRPC and never starts them.

The pod's translation server is upstream's prebuilt image by default on arm64
hosts (it is linux/arm64 only, with January 2025 translators) and the source
build everywhere else. `just translator-image
[translators]` builds the pinned `TRANSLATION_SERVER_REF` from source with
`deploy/translator/Containerfile` (Node 24, the submodules that commit pins,
optionally another `zotero/translators` ref such as `master`), and
`LABORO_TRANSLATOR_FROM=source just services-up` runs it, building it first when
it is missing. To bump the server, change `TRANSLATION_SERVER_REF` in the
`justfile`.

Ports, the pod name and the volume names are `justfile` variables, so a second
pod can run next to the default one:

```bash
just SERVICES_POD=laboro-test QDRANT_PORT=7333 QDRANT_GRPC_PORT=7334 MINERU_PORT=8001 \
  QDRANT_VOLUME=laboro-test-qdrant-data MINERU_VOLUME=laboro-test-mineru-models services-up flash
```

An optional ignored test (`live_store_roundtrip`) exercises the Qdrant store
against a local Qdrant 1.20.3 service using the pinned `qdrant-client` 1.20.0.
It is not part of normal test runs, never starts a service, and works in a
uniquely named temporary collection that it removes afterward. Run it by
setting the gRPC endpoint:

```bash
QDRANT_URL=http://127.0.0.1:6334 cargo nextest run --locked --all-features --run-ignored ignored-only -E 'test(live_store_roundtrip)'
```

### Documentation

The user documentation is a [Zensical](https://zensical.org) site: the pages
are in `docs/`, the navigation, theme and Markdown extensions in
`zensical.toml`. The Zensical version is pinned in the `justfile`
(`ZENSICAL_VERSION`) and in `.github/workflows/docs.yml`; change both together.

```bash
just docs          # serve on localhost:8000 with live reload (needs uv)
just docs-build    # build into site/ (git-ignored); --strict fails on broken links
```

`docs/configuration.md` includes `src/config/sample.toml` with a snippet
(`--8<--`), so the annotated sample cannot drift from `laboro config init`;
a missing file fails the build. The reference part of `docs/cli.md` is
generated from the clap parser; after changing an argument or help text, run
`UPDATE_CLI_DOCS=1 cargo nextest run cli_reference` (the test fails until the
file matches). Benchmark figures on `docs/benchmarks.md` come
from the design records under `openspec/changes/archive/`; name the source of
any figure you add.

The `Docs` workflow builds the site on pull requests that touch it, and builds
and deploys it to GitHub Pages on pushes to `trunk` (and on manual dispatch).
Publishing needs *Settings > Pages > Source: GitHub Actions* once.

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

## Documentation recordings

The GIFs in `docs/assets/demo/` are recorded with [VHS](https://github.com/charmbracelet/vhs)
from the tapes in `docs/tapes/`, against the "Landmark Papers" collection of the
MCP Test library. `just docs-gifs` lists what it needs, starts every run from an
empty demo collection and cache, and cleans up after itself. Re-record them
when a change alters what `extract`, `sync`, `status`, `search`, `item list` or
`item add` print, and before a release that did.

## Release Process

Releases are automated via `cargo-release` + `cargo-dist`:

```bash
just changelog              # regenerate CHANGELOG.md (requires GITHUB_TOKEN or gh auth)
just release patch          # patch|minor|major; use --dry-run to preview
```

The release process:
1. `git-cliff` generates the changelog (pre-release hook)
2. `cargo-release` bumps the version, creates a signed tag, and pushes
3. `cargo-dist` builds release artifacts and publishes to GitHub Releases,
   the Homebrew tap and crates.io (via `.github/workflows/v-release.yml`; the
   crates.io job is the custom publish job `.github/workflows/publish-crates.yml`)
4. `CHANGELOG.md` must exist and be non-empty before tagging

The crates.io job needs the repository secret `CARGO_REGISTRY_TOKEN`, added once
under Settings > Secrets and variables > Actions: a crates.io API token with the
`publish-new` and `publish-update` scopes, optionally restricted to the crate
`laboro`. Check that the crate still packages and builds on its own with
`cargo publish -p laboro --dry-run` (`cargo package -p laboro --list` shows its
files; `include` in `Cargo.toml` selects them). After changing
`dist-workspace.toml`, regenerate the release workflow with `dist generate`
(the pre-commit hook does this).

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
