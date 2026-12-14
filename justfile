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

# Pinned local Qdrant development service (external runtime, developer-only).
# The application never manages this server; these recipes are convenience only.
QDRANT_VERSION := "1.19.0"
QDRANT_CONTAINER := "zotero-mcp-qdrant"
QDRANT_VOLUME := "zotero-mcp-qdrant-data"

[doc("Verify environment variables required for backend")]
[private]
[script("fish")]
_check-env:
    if not test -f .env
        echo "{{ warn }} .env file not found" >&2;
        echo "" >&2;
        echo "{{ hint }} Run 'just setup' to configure your environment." >&2;
        exit 1;
    end

    set MISSING

    for var in {{ required_vars }}
        if not set -q $var
            set -a MISSING "$var"
        end
    end

    if test (count $MISSING) -gt 0
        echo "{{ fail }} Missing required environment variables:" >&2;
        for var in $MISSING
            echo " - $var" >&2;
        end
        echo "" >&2;
        echo "{{ hint }} Run 'just setup' to configure your environment." >&2;
    else
        echo "{{ ok }} All required environment variables are set."
    end

[doc("Set up local environment from example")]
[group("dev")]
[private]
[script("fish")]
_setup-env:
    if test -f .env
        echo "{{ ok }} .env already exists." >&2
        echo "{{ hint }} Remove it first if you want a new setup." >&2
    else
        cp .env.example .env
        echo "{{ progress }} Created .env from .env.example" >&2
        echo "{{ hint }} Please open .env and fill in the mandatory variables" >&2
    end

[doc("Install pre-commit hooks")]
[group("dev")]
[private]
[script("fish")]
_install-hooks:
    if not type -q pre-commit
        uv tool install pre-commit || { echo "{{ warn }} uv tool install pre-commit failed" >&2; exit 1; }
    end
    pre-commit install-hooks || true
    echo "{{ ok }} Pre-commit hooks installed and enabled." >&2

[doc("Setup development environment")]
[group("dev")]
setup-dev: _setup-env _install-hooks

[doc("Run example binaries and verify they exit without error")]
[group("test")]
[script("fish")]
test-examples:
    echo "{{ progress }} Running example binaries..." >&2
    cargo run --example list_tools > /dev/null
    if test $status -eq 0
        echo "{{ ok }} Examples ran successfully." >&2
    end

[doc("Run the MCP tool-surface snapshot tests; on failure, open the insta review automatically")]
[group("test")]
[script("fish")]
test-snapshots:
    echo "{{ progress }} Running snapshot tests..." >&2
    if not cargo nextest run --package zotero-mcp -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast
        echo "{{ warn }} Snapshot tests failed — opening snapshot review..." >&2
        cargo insta review
        echo "{{ progress }} Re-running snapshot tests after review..." >&2
        cargo nextest run --package zotero-mcp -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast
    end
    if test $status -eq 0
        echo "{{ ok }} Snapshot tests passed." >&2
    end

[doc("Test all the project targets")]
[group("test")]
[script("fish")]
test: test-examples test-snapshots
    echo "{{ progress }} Running all tests..." >&2
    cargo nextest run --workspace --no-fail-fast

[doc("Start the pinned MinerU CLI with --help; uvx may download Python and packages")]
[group("test")]
[script("sh")]
smoke-mineru-toolchain:
    cargo nextest run --package zotero-mcp --locked --all-features --run-ignored ignored-only -E 'test(pinned_mineru_toolchain_starts)'

[doc("Run unit tests (main crate only, no integration; excludes snapshot tests)")]
[group("test")]
[script("fish")]
test-unit:
    echo "{{ progress }} Running unit tests..." >&2
    cargo nextest run --package zotero-mcp -E 'not test(mcp_tool_surface_snapshot)' --no-fail-fast

[doc("Bootstrap read integration tests")]
[group("test")]
[script("fish")]
test-integration-read-bootstrap:
    echo "{{ progress }} Running read integration tests bootstrap..." >&2
    cargo run --package zotero-mcp-tests --bin zotero-mcp-test-helper -- read-tests-bootstrap

[doc("Cleanup read integration tests")]
[group("test")]
[script("fish")]
test-integration-read-cleanup:
    echo "{{ progress }} Running read integration tests cleanup..." >&2
    cargo run --package zotero-mcp-tests --bin zotero-mcp-test-helper -- read-tests-cleanup

[doc("Run read integration tests")]
[group("test")]
[script("fish")]
test-integration-read:
    echo "{{ progress }} Running read integration tests..." >&2
    cargo nextest run --workspace -E 'package(zotero-mcp-tests) & test(read_integration)' --no-fail-fast

[doc("Run write integration tests")]
[group("test")]
[script("fish")]
test-integration-write:
    echo "{{ progress }} Running write integration tests..." >&2
    cargo nextest run --workspace -E 'package(zotero-mcp-tests) & test(write_integration)' --no-fail-fast -j 4

[doc("Run all integration tests (read + write)")]
[group("test")]
[script("fish")]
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
[script("fish")]
_gh-authenticated:
    if not type -q gh
        echo "{{ fail }} GITHUB_TOKEN is not set and gh CLI is not installed." >&2
        echo "{{ hint }} Install gh and run: gh auth login" >&2
        exit 1
    end
    if not gh auth status &>/dev/null
        echo "{{ fail }} gh CLI is not authenticated. Run: gh auth login" >&2
        exit 1
    end

[doc("Regenerate CHANGELOG.md with enriched GitHub metadata.")]
[group("release")]
[script("fish")]
changelog: _gh-authenticated
    if not set -q GITHUB_TOKEN
        set -gx GITHUB_TOKEN (gh auth token)
    end
    git-cliff -o CHANGELOG.md
    if test $status -eq 0
        echo "{{ ok }} CHANGELOG.md generated." >&2
        echo "{{ hint }} Review the changes, then stage and commit if needed." >&2
    else
        echo "{{ fail }} CHANGELOG.md generation failed." >&2
    end

[arg('level', pattern='patch|minor|major', help="Release level")]
[arg('dry-run', long='dry-run', value="true", help="Dry-run mode")]
[doc("Release a new version (patch, minor, or major).")]
[group("release")]
[script("fish")]
release level="patch" dry-run="false": _gh-authenticated
    if not type -q cargo-release
        echo "{{ fail }} cargo-release is not installed." >&2
        echo "{{ hint }} Install it with: cargo install cargo-release" >&2
        exit 1
    end

    set -l RELEASE_STASHED 0
    if not git diff-index --quiet HEAD --
        echo "{{ progress }} Stashing unstaged changes before release..." >&2 && git stash push -u -m "just-release-autostash" &> /dev/null && echo "{{ ok }} Stashed" >&2
        set RELEASE_STASHED 1
    end

    function cleanup
        if test $RELEASE_STASHED -eq 1
            echo -n "{{ progress }} Restoring stashed changes..." >&2 && git stash pop --quiet or true && echo "{{ ok }} Restored" >&2
        end
    end

    if not set -q GITHUB_TOKEN 
        set -gx GITHUB_TOKEN (gh auth token)
    end
    SKIP=lockfile-check cargo release -p zotero-mcp --no-publish --push-remote origin {{ level }} {{ if dry-run == "false" { "--execute" } else { "" } }}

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
    cargo doc --document-private-items {{ if open == "true" { "--open" } else { "" } }}

# NOTE: Unused argument is intentional. If one needs to supply a glob with a '('...')' path this would try to substitute
# and fail
[doc("Generate a JSON schema from sample JSON files using `quicktype`.")]
[group("schema")]
[positional-arguments]
[script("fish")]
gen-schema output +files:
    echo "{{ progress }} Generating schema {{ output }} from $(count $argv[2..]) sample file(s)..." >&2
    quicktype -o "{{ output }}" --src-lang json --lang schema $argv[2..] 
    if test $status -eq 0
        echo "{{ ok }} Schema written to {{ output }}" >&2
    else
        echo "{{ fail }} Schema generation failed." >&2
    end

# Deterministically regenerate the MinerU `content_list_v2` base ("global") and
# per-type ("content part") schemas from a developer-local corpus of
# `content_list_v2.json` output files. Only the derived schemas (base + per-type
# in schemas/mineru/content/) are version-controlled; the source corpus is NOT.
#
# Steps (conduct, docstring): (1) run quicktype over the complete corpus to
# produce the base schema; (2) use jq to enumerate the sorted distinct top-level
# `type` values (never from `content.type`); (3) for each type write a single
# JSON block-array sample and run quicktype again to produce one per-type schema;
# (4) write the base + per-type schemas to the version-controlled location.
#
# Fails loudly when the corpus is malformed, a block lacks `type`, the discovered
# type set is empty, or a type group has no blocks.
[doc("Regenerate the MinerU content_list_v2 base + per-type schemas from a local corpus directory")]
[group("schema")]
[positional-arguments]
[script("fish")]
gen-mineru-content-list corpus:
    set -l SCHEMA_DIR schemas/mineru
    set -l CONTENT_DIR $SCHEMA_DIR/content
    mkdir -p $CONTENT_DIR

    # Collect corpus files (all *content_list_v2.json under the corpus dir).
    set -l corpus_files (find "{{ corpus }}" -type f -name "*content_list_v2.json" | sort)
    if test (count $corpus_files) -eq 0
        echo "{{ fail }} No content_list_v2.json files found under {{ corpus }}" >&2
        exit 1
    end
    echo "{{ progress }} Regenerating MinerU content_list_v2 schemas from $(count $corpus_files) corpus file(s)..." >&2

    # 1. Base / global schema from the complete corpus.
    quicktype -o $SCHEMA_DIR/content_list_v2.schema.json --src-lang json --lang schema $corpus_files
    or exit 1

    # 2. Discover the sorted distinct top-level `type` values across the whole
    #    corpus (slurp all files, then file->page->block, collect `.type`).
    set -l types (jq -s -r '[.[][][].type] | unique | sort[]' $corpus_files | string match -r '.+')
    if test (count $types) -eq 0
        echo "{{ fail }} No top-level type values discovered; is the corpus well-formed page/block arrays?" >&2
        exit 1
    end
    echo "{{ progress }} Discovered types: $types" >&2

    # 3. One schema per type.
    set -l TMP (mktemp -d)
    for t in $types
        # Filter the matching blocks (flatten all files/pages) into one JSON array.
        jq -s -c "[.[][][] | select(.type == \"$t\")]" $corpus_files > $TMP/$t.json
        or begin
            echo "{{ fail }} Invalid block array for type $t" >&2
            rm -rf $TMP
            exit 1
        end
        if test (jq length $TMP/$t.json) -eq 0
            echo "{{ fail }} Type group $t inferred no blocks (missing discriminator or empty group)" >&2
            rm -rf $TMP
            exit 1
        end
        quicktype -o $CONTENT_DIR/$t.schema.json --src-lang json --lang schema $TMP/$t.json
        or begin
            echo "{{ fail }} quicktype failed for type $t" >&2
            rm -rf $TMP
            exit 1
        end
    end
    rm -rf $TMP

    echo "{{ ok }} Regenerated base and $(count $types) per-type schemas under $SCHEMA_DIR" >&2

[doc("Run clippy")]
[group("dev")]
@lint:
    cargo clippy --all-targets --all-features -- --deny warnings --no-deps

# Refresh the checked-in Zotero API catalog snapshot and its provenance.
#
# Developer-only maintenance step: it performs a conditional GET against the
# official `https://api.zotero.org/schema` endpoint, validates the response and
# publishes `schemas/zotero/api-schema.json` together with
# `api-schema.provenance.json` (source URL, version, ETag, SHA-256). The build
# never fetches schemas; it only reads the committed pair. The helper is a
# self-contained PEP 723 uv script with no third-party dependencies, so it needs
# `uv` but no separate Python install. Review and commit the resulting pair
# explicitly.
[doc("Refresh the checked-in Zotero API catalog snapshot (developer-only, requires uv and network)")]
[group("schema")]
@refresh-zotero-schema:
    uv run --script scripts/refresh_zotero_schema.py

[doc("List every MCP tool the server exposes (name, description, parameters)")]
[group("example")]
list-tools:
    cargo run --example list_tools

# Local Qdrant development service.
#
# Qdrant is an externally managed service in V1: the application only consumes a
# configured endpoint. These recipes start, wait for, and stop a disposable
# Podman container using the pinned official image, publishing REST and gRPC on
# loopback only. Data lives in the named volume, which stop never deletes.
[doc("Start the pinned local Qdrant container (Podman, loopback only)")]
[group("qdrant")]
[script("fish")]
qdrant-start:
    set -l container {{ QDRANT_CONTAINER }}
    podman container exists $container
    set -l exists_status $status
    if test $exists_status -eq 0
        echo "{{ fail }} Container $container already exists; qdrant-start never replaces it." >&2
        echo "{{ hint }} Stop it first with 'just qdrant-stop' (the data volume is retained)." >&2
        exit 1
    end
    if test $exists_status -ne 1
        echo "{{ fail }} Could not inspect container $container (podman exit $exists_status)." >&2
        exit $exists_status
    end
    podman run --detach --name $container --publish 127.0.0.1:6333:6333 --publish 127.0.0.1:6334:6334 --volume {{ QDRANT_VOLUME }}:/qdrant/storage docker.io/qdrant/qdrant:v{{ QDRANT_VERSION }}
    or exit 1
    echo "{{ ok }} Started $container. Wait for readiness with 'just qdrant-ready'." >&2

[doc("Wait until the local Qdrant REST endpoint reports ready")]
[group("qdrant")]
[script("fish")]
qdrant-ready attempts="30":
    set -l attempts {{ attempts }}
    set -l url http://127.0.0.1:6333/readyz
    for attempt in (seq 1 $attempts)
        if curl --fail --silent --show-error --max-time 2 $url >/dev/null 2>&1
            echo "{{ ok }} Qdrant is ready at $url." >&2
            exit 0
        end
        sleep 1
    end
    echo "{{ fail }} Qdrant was not ready at $url after $attempts attempt(s)." >&2
    exit 1

[doc("Stop and remove the local Qdrant container (the data volume is retained)")]
[group("qdrant")]
[script("fish")]
qdrant-stop:
    set -l container {{ QDRANT_CONTAINER }}
    podman container exists $container
    set -l exists_status $status
    if test $exists_status -eq 1
        echo "{{ hint }} Container $container is already absent." >&2
        exit 0
    end
    if test $exists_status -ne 0
        echo "{{ fail }} Could not inspect container $container (podman exit $exists_status)." >&2
        exit $exists_status
    end
    podman stop --time 10 $container
    or exit 1
    podman rm $container
    or exit 1
    echo "{{ ok }} Removed $container; volume {{ QDRANT_VOLUME }} retained." >&2
