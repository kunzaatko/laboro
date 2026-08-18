set shell := ["bash", "-cu"]
set dotenv-load

hint := BLUE + "" + NORMAL
progress := CYAN + "●" + NORMAL
ok := GREEN + "✓" + NORMAL
warn := YELLOW + "⚠" + NORMAL
fail := RED + "✗" + NORMAL

[doc("Default recipe shows available commands")]
[private]
default:
    @just --list

required_vars := ""

[doc("Verify environment variables required for backend")]
[private]
[script("bash")]
_check-env:
    set -euo pipefail
    if [ ! -f .env ]; then
        echo "{{ warn }} .env file not found" >&2;
        echo "" >&2;
        echo "{{ hint }} Run 'just setup' to configure your environment." >&2;
        exit 1;
    fi

    MISSING=()

    for var in {{ required_vars }}; do
        if [[ -z "${!var:-}" ]]; then
            MISSING+=("$var")
        fi
    done

    if [[ ${#MISSING[@]} -gt 0 ]]; then
        echo "{{ fail }} Missing required environment variables:" >&2;
        for var in "${MISSING[@]}"; do
            echo " - $var" >&2;
        done
        echo "" >&2;
        echo "{{ hint }} Run 'just setup' to configure your environment." >&2;
        exit 1
    fi

    echo "{{ ok }} All required environment variables are set."

[doc("Set up local environment from example")]
[group("dev")]
[private]
[script("bash")]
_setup-env:
    if [ -f .env ]; then
        echo "{{ ok }} .env already exists." >&2
        echo "{{ hint }} Remove it first if you want a new setup." >&2
    else
        cp .env.example .env
        echo "{{ progress }} Created .env from .env.example" >&2
        echo "{{ hint }} Please open .env and fill in the mandatory variables" >&2
    fi

[doc("Install pre-commit hooks")]
[group("dev")]
[private]
[script("bash")]
_install-hooks:
    set -uo pipefail
    if ! command -v pre-commit &> /dev/null; then
        uv tool install pre-commit || { echo "{{ warn }} uv tool install pre-commit failed" >&2; exit 1; }
    fi
    pre-commit install-hooks || true
    echo "{{ ok }} Pre-commit hooks installed and enabled." >&2

[doc("Setup development environment")]
[group("dev")]
setup-dev: _setup-env _install-hooks

[doc("Run example binaries and verify they exit without error")]
[group("test")]
[script("bash")]
test-examples:
    set -euo pipefail
    echo "{{ progress }} Running example binaries..." >&2
    cargo run --example list_tools > /dev/null
    echo "{{ ok }} Examples ran successfully." >&2

[doc("Run the MCP tool-surface snapshot tests; on failure, open the insta review automatically")]
[group("test")]
[script("bash")]
test-snapshots:
    set -euo pipefail
    echo "{{ progress }} Running snapshot tests..." >&2
    if ! cargo nextest run --package zotero-mcp -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast; then
        echo "{{ warn }} Snapshot tests failed — opening snapshot review..." >&2
        cargo insta review
        echo "{{ progress }} Re-running snapshot tests after review..." >&2
        cargo nextest run --package zotero-mcp -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast
    fi
    echo "{{ ok }} Snapshot tests passed." >&2

[doc("Test all the project targets")]
[group("test")]
[script("bash")]
test: test-examples test-snapshots
    set -euo pipefail
    echo "{{ progress }} Running all tests..." >&2
    cargo nextest run --workspace --no-fail-fast

[doc("Run unit tests (main crate only, no integration; excludes snapshot tests)")]
[group("test")]
[script("bash")]
test-unit:
    echo "{{ progress }} Running unit tests..." >&2
    cargo nextest run --package zotero-mcp -E 'not test(mcp_tool_surface_snapshot)' --no-fail-fast

[doc("Bootstrap read integration tests")]
[group("test")]
[script("bash")]
test-integration-read-bootstrap:
    echo "{{ progress }} Running read integration tests bootstrap..." >&2
    cargo run --package zotero-mcp-tests --bin zotero-mcp-test-helper -- read-tests-bootstrap

[doc("Cleanup read integration tests")]
[group("test")]
[script("bash")]
test-integration-read-cleanup:
    echo "{{ progress }} Running read integration tests cleanup..." >&2
    cargo run --package zotero-mcp-tests --bin zotero-mcp-test-helper -- read-tests-cleanup

[doc("Run read integration tests")]
[group("test")]
[script("bash")]
test-integration-read:
    echo "{{ progress }} Running read integration tests..." >&2
    cargo nextest run --workspace -E 'package(zotero-mcp-tests) & test(read_integration)' --no-fail-fast

[doc("Run write integration tests")]
[group("test")]
[script("bash")]
test-integration-write:
    echo "{{ progress }} Running write integration tests..." >&2
    cargo nextest run --workspace -E 'package(zotero-mcp-tests) & test(write_integration)' --no-fail-fast

[doc("Run all integration tests (read + write)")]
[group("test")]
[script("bash")]
test-integration:
    echo "{{ progress }} Running all integration tests..." >&2
    cargo nextest run --package zotero-mcp-tests --no-fail-fast

[doc("""
Internal: ensure a GitHub token is available for remote metadata.
Priority:
1. GITHUB_TOKEN environment variable
2. gh CLI (via `gh auth token`)
""")]
[group("release")]
[private]
[script("bash")]
_gh-authenticated:
    set -euo pipefail
    if ! command -v gh &>/dev/null; then
        echo "{{ fail }} GITHUB_TOKEN is not set and gh CLI is not installed." >&2
        echo "{{ hint }} Install gh and run: gh auth login" >&2
        exit 1
    fi
    if ! gh auth status &>/dev/null; then
        echo "{{ fail }} gh CLI is not authenticated. Run: gh auth login" >&2
        exit 1
    fi

[doc("Regenerate CHANGELOG.md with enriched GitHub metadata.")]
[group("release")]
[script("bash")]
changelog: _gh-authenticated
    set -euo pipefail
    if [ -z "${GITHUB_TOKEN:-}" ]; then export GITHUB_TOKEN="$(gh auth token)"; fi
    git-cliff -o CHANGELOG.md
    echo "{{ ok }} CHANGELOG.md generated." >&2
    echo "{{ hint }} Review the changes, then stage and commit if needed." >&2

[arg('level', pattern='patch|minor|major', help="Release level")]
[arg('dry-run', long='dry-run', value="true", help="Dry-run mode")]
[doc("Release a new version (patch, minor, or major).")]
[group("release")]
[script("bash")]
release level="patch" dry-run="false": _gh-authenticated
    set -euo pipefail
    if ! command -v cargo-release &> /dev/null; then
        echo "{{ fail }} cargo-release is not installed." >&2
        echo "{{ hint }} Install it with: cargo install cargo-release" >&2
        exit 1
    fi

    RELEASE_STASHED=0
    if ! git diff-index --quiet HEAD --; then
        echo "{{ progress }} Stashing unstaged changes before release..." >&2 && git stash push -u -m "just-release-autostash" &> /dev/null && echo "{{ ok }} Stashed" >&2
        RELEASE_STASHED=1
    fi

    cleanup() {
        if [ "$RELEASE_STASHED" -eq 1 ]; then
            echo -n "{{ progress }} Restoring stashed changes..." >&2 && git stash pop --quiet || true && echo "{{ ok }} Restored" >&2
        fi
    }
    trap cleanup EXIT

    if [ -z "${GITHUB_TOKEN:-}" ]; then export GITHUB_TOKEN="$(gh auth token)"; fi
    SKIP=lockfile-check cargo release -p zotero-mcp-server --no-publish --push-remote origin {{ level }} {{ if dry-run == "false" { "--execute" } else { "" } }}

    {{ if dry-run == "true" { 'echo "' + progress + ' Restoring CHANGELOG.md..." >&2 && git restore CHANGELOG.md &&
    echo "' + ok + ' Restored" >&2' } else { 'echo "' + ok + ' Released: $(git describe --tags)" >&2' } }}

[doc("Build the release binary")]
[group("dev")]
@build-release:
    cargo build --workspace --release

[doc("Build the debug binary")]
[group("dev")]
@build:
    cargo build --workspace

[doc("Format the code")]
[group("dev")]
@format:
    cargo fmt

[doc("Clean generated artifacts")]
[group("dev")]
@clean:
    cargo clean

[arg('open', long="open", value="true", help="Open the docs in a browser")]
[doc("Build documentation")]
[group("dev")]
@doc open="false":
    cargo doc {{ if open == "true" { "--open" } else { "" } }}

[doc("Run clippy")]
[group("dev")]
@lint:
    cargo clippy --all-targets --all-features -- --deny warnings --no-deps

[doc("List every MCP tool the server exposes (name, description, parameters)")]
[group("example")]
list-tools:
    cargo run --example list_tools
