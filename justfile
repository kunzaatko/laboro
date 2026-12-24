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

# Local development services (external runtimes, developer-only): Qdrant,
# MinerU and the Zotero translation server in one Podman pod. Laboro only consumes their endpoints and never
# starts or manages them; these recipes are convenience only. Override any of
# these per call, e.g. `just QDRANT_PORT=7333 services-up`.
SERVICES_POD := "laboro"

# Pinned Qdrant; REST and gRPC on loopback.
QDRANT_VERSION := "1.20.3"
QDRANT_VOLUME := "laboro-qdrant-data"
QDRANT_PORT := "6333"
QDRANT_GRPC_PORT := "6334"

# Pinned MinerU API server, either in the pod (`services-up`) or native
# (`mineru-serve`); both listen on MINERU_HOST:MINERU_PORT.
MINERU_VERSION := "4.4.6"
MINERU_HOST := "127.0.0.1"
MINERU_PORT := "8000"
MINERU_IMAGE := "localhost/laboro-mineru:" + MINERU_VERSION
MINERU_VOLUME := "laboro-mineru-models"
# The server's own per-file limit (`--task-timeout`, default 1 h); kept high so
# `[mineru].parse_timeout` decides when a parse is too long.
MINERU_TASK_TIMEOUT := "86400"

# Zotero translation server (metadata lookups by DOI, ISBN, PMID, arXiv ID), in
# the pod for every tier. TRANSLATOR_FROM (or LABORO_TRANSLATOR_FROM) selects
# `image`, upstream's pinned prebuilt image (linux/arm64 only, January 2025), or
# `source`, the pinned server commit built locally by `just translator-image`
# for the host's architecture with newer translators. The default is `image` on
# arm64 hosts and `source` elsewhere, where the prebuilt image cannot run.
TRANSLATOR_FROM := env("LABORO_TRANSLATOR_FROM", if arch() == "aarch64" { "image" } else { "source" })
TRANSLATOR_PREBUILT_IMAGE := "docker.io/zotero/translation-server:2.0.6@sha256:a80abfaaab0d84c8cc4b0ef79e4fde94b391420ee3a1e69d680fc89a18bff115"
TRANSLATION_SERVER_REF := "dc641b4e03bd0ac9060ece42e4b823301475afbd"
TRANSLATOR_SOURCE_IMAGE := "localhost/laboro-translator:" + TRANSLATION_SERVER_REF
TRANSLATOR_IMAGE := if TRANSLATOR_FROM == "source" { TRANSLATOR_SOURCE_IMAGE } else { TRANSLATOR_PREBUILT_IMAGE }
TRANSLATOR_PORT := "1969"

# Extra `podman run` arguments for the MinerU container. On Linux with an NVIDIA
# GPU and the NVIDIA Container Toolkit's CDI spec, pass the GPU through (and
# build the image with `just mineru-image '[torch]'`):
# MINERU_PODMAN_ARGS := "--device nvidia.com/gpu=all"
MINERU_PODMAN_ARGS := ""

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
    if not cargo nextest run --package laboro -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast
        echo "{{ warn }} Snapshot tests failed — opening snapshot review..." >&2
        cargo insta review
        echo "{{ progress }} Re-running snapshot tests after review..." >&2
        cargo nextest run --package laboro -E 'test(mcp_tool_surface_snapshot)' --no-fail-fast
    end
    if test $status -eq 0
        echo "{{ ok }} Snapshot tests passed." >&2
    end

[doc("Run the pipeline snapshots (how two papers are chunked, enriched and embedded) and review changes")]
[group("test")]
snapshots:
    cargo insta test --review --package laboro --lib -- semantic::pipeline_snapshots

[doc("Run unit, snapshot, read and local write integration tests (needs Zotero on the test profile); no web API writes")]
[group("test")]
[script("fish")]
test: test-examples test-snapshots
    echo "{{ progress }} Running tests (default profile: no web API writes)..." >&2
    cargo nextest run --workspace --no-fail-fast

[doc("Final gate before merging or releasing: every test, including writes to the live Zotero web API")]
[group("test")]
[script("fish")]
test-gate: test-examples
    echo "{{ progress }} Running the final gate (gate profile: includes web API writes)..." >&2
    cargo nextest run --workspace --locked --all-features --profile gate --no-fail-fast

[doc("Run unit tests (main crate only, no integration; excludes snapshot tests)")]
[group("test")]
[script("fish")]
test-unit:
    echo "{{ progress }} Running unit tests..." >&2
    cargo nextest run --package laboro -E 'not test(mcp_tool_surface_snapshot)' --no-fail-fast

[doc("Bootstrap read integration tests")]
[group("test")]
[script("fish")]
test-integration-read-bootstrap:
    echo "{{ progress }} Running read integration tests bootstrap..." >&2
    cargo run --package laboro-tests --bin laboro-test-helper -- read-tests-bootstrap

[doc("Cleanup read integration tests")]
[group("test")]
[script("fish")]
test-integration-read-cleanup:
    echo "{{ progress }} Running read integration tests cleanup..." >&2
    cargo run --package laboro-tests --bin laboro-test-helper -- read-tests-cleanup

[doc("Run read integration tests")]
[group("test")]
[script("fish")]
test-integration-read:
    echo "{{ progress }} Running read integration tests..." >&2
    cargo nextest run --workspace -E 'package(laboro-tests) & test(read_integration)' --no-fail-fast

[doc("Run the write integration tests through the local API (needs a key from `laboro zotero authorize`)")]
[group("test")]
[script("fish")]
test-integration-write:
    echo "{{ progress }} Running local write integration tests..." >&2
    cargo nextest run --workspace -E 'package(laboro-tests) & test(local_write_integration)' --no-fail-fast

[doc("Run the web write integration subset against the live Zotero web API (rate limited: final gate only)")]
[group("test")]
[script("fish")]
test-integration-write-web:
    echo "{{ progress }} Running web write integration tests..." >&2
    cargo nextest run --workspace --profile gate -E 'package(laboro-tests) & test(web_write_integration)' --no-fail-fast -j 4

[doc("Run all integration tests (read + write)")]
[group("test")]
[script("fish")]
test-integration:
    echo "{{ progress }} Running all integration tests..." >&2
    cargo nextest run --package laboro-tests --profile gate --no-fail-fast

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
    SKIP=lockfile-check cargo release -p laboro --no-publish --push-remote origin {{ level }} {{ if dry-run == "false" { "--execute" } else { "" } }}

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

# Pinned Zensical for the documentation site (zensical.toml, docs/); keep it equal
# to ZENSICAL_VERSION in .github/workflows/docs.yml.
ZENSICAL_VERSION := "0.1.6"

[doc("Serve the documentation site with live reload on localhost:8000")]
[group("docs")]
docs:
    uvx "zensical@{{ ZENSICAL_VERSION }}" serve --open

[doc("Build the documentation site into site/; fails on warnings such as broken links")]
[group("docs")]
docs-build:
    uvx "zensical@{{ ZENSICAL_VERSION }}" build --strict --clean

# Needs Zotero on the MCP Test library (with its "Landmark Papers" collection),
# `just services-up none`, `just mineru-serve flash 1`, Ollama with the demo
# config's models and `llama-server -hf gpustack/bge-reranker-v2-m3-GGUF:Q8_0
# --reranking --port 8080 -c 8192 -b 8192 -ub 8192` (a rerank input must fit
# one batch). Each run starts from an empty demo collection and
# cache, so the recordings show the same work every time.
[doc("Record the documentation GIFs in docs/assets/demo/ with VHS")]
[group("docs")]
docs-gifs:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release --locked -q
    # Paths under /tmp, so that the recordings show no home directory; the Zotero
    # local key stays in .demo/ between runs.
    export PATH="$PWD/target/release:$PATH" LABORO_CONFIG_DIR=/tmp/laboro LABORO_CACHE_DIR=/tmp/laboro/cache
    unset ZOTERO_API_KEY
    mkdir -p .demo docs/assets/demo
    # Removes the demo points and all cached work.
    clean() {
        curl -sf -X DELETE http://localhost:6333/collections/laboro_test_demo >/dev/null || true
        rm -rf "$LABORO_CONFIG_DIR"
    }
    reset() {
        clean
        mkdir -p "$LABORO_CACHE_DIR"
        cp docs/tapes/demo.toml "$LABORO_CONFIG_DIR/config.toml"
        if [[ -f .demo/zotero-local-keys.json ]]; then
            ln -s "$PWD/.demo/zotero-local-keys.json" "$LABORO_CACHE_DIR/"
        fi
    }
    trap clean EXIT
    reset
    vhs docs/tapes/extract.tape
    reset
    for tape in sync status search eval usage list add; do vhs "docs/tapes/$tape.tape"; done

# Local MinerU API server. Runs in the foreground until interrupted; the first
# start downloads Python, MinerU and its models. `flash` and `basic` are the
# small-model tiers that run on CPU; `standard` (the default) gives clean LaTeX
# for equations and tables. `concurrency` is the number of documents the server
# parses at once (`mineru-api --concurrency`, default 1); `[mineru].concurrency`
# only limits how many tasks Laboro sends.
[doc("Run the pinned MinerU API server in the foreground (tier: flash|basic|standard|advanced; documents parsed at once)")]
[group("mineru")]
mineru-serve tier="standard" concurrency="1":
    uvx --python 3.12 --from "mineru=={{ MINERU_VERSION }}" mineru-api --host {{ MINERU_HOST }} --port {{ MINERU_PORT }} --tier {{ tier }} --concurrency {{ concurrency }} --task-timeout {{ MINERU_TASK_TIMEOUT }}

[doc("Check that the local MinerU API server is ready")]
[group("mineru")]
mineru-ready:
    curl --fail --silent --show-error http://{{ MINERU_HOST }}:{{ MINERU_PORT }}/v1/health

# MinerU's OpenAPI document for the generated client: fetched from the running
# server and converted from OpenAPI 3.1 to the 3.0 that Progenitor reads by
# build_support/mineru_openapi.py (deterministic; its rules are listed there).
[doc("Refresh openapi/mineru-api.json from the running MinerU server")]
[group("mineru")]
mineru-openapi:
    curl --fail --silent --show-error http://{{ MINERU_HOST }}:{{ MINERU_PORT }}/openapi.json | python3 -I build_support/mineru_openapi.py > openapi/mineru-api.json.tmp
    mv openapi/mineru-api.json.tmp openapi/mineru-api.json

[doc("Run clippy")]
[group("dev")]
@lint:
    cargo clippy --all-targets --all-features -- --deny warnings --no-deps

[doc("List every MCP tool the server exposes (name, description, parameters)")]
[group("example")]
list-tools:
    cargo run --example list_tools

# Image for the pod's MinerU container (deploy/mineru/Containerfile). The pinned
# MinerU has no CPU image of its own; without extras it runs on CPU (ONNX Runtime
# and llama.cpp). On Linux with an NVIDIA GPU, build with extras `[torch]` (or
# `[full]` for vLLM) and set MINERU_PODMAN_ARGS.
[doc("Build the pinned MinerU API server image for the services pod (extras: '' or '[torch]' or '[full]')")]
[group("mineru")]
[script("fish")]
mineru-image extras="":
    echo "{{ progress }} Building {{ MINERU_IMAGE }} (mineru{{ extras }}=={{ MINERU_VERSION }})..." >&2
    podman build --build-arg MINERU_VERSION={{ MINERU_VERSION }} --build-arg 'MINERU_EXTRAS={{ extras }}' --tag {{ MINERU_IMAGE }} deploy/mineru
    or begin
        echo "{{ fail }} Building {{ MINERU_IMAGE }} failed." >&2
        exit 1
    end
    echo "{{ ok }} Built {{ MINERU_IMAGE }}." >&2

# Image for the pod's translation server built from source
# (deploy/translator/Containerfile): the pinned server commit with the modules
# it pins, for the host's architecture. `translators` overrides the translators
# (a commit, branch or tag of zotero/translators; `master` for the newest site
# fixes); rerun to refresh. Used by `services-up` with TRANSLATOR_FROM=source.
[doc("Build the translation server image from source (translators: '' for the pinned commit, or a ref such as 'master')")]
[group("services")]
[script("fish")]
translator-image translators="":
    echo "{{ progress }} Building {{ TRANSLATOR_SOURCE_IMAGE }} (translators: {{ if translators == "" { "pinned" } else { translators } }})..." >&2
    podman build --build-arg TRANSLATION_SERVER_REF={{ TRANSLATION_SERVER_REF }} --build-arg 'TRANSLATORS_REF={{ translators }}' --tag {{ TRANSLATOR_SOURCE_IMAGE }} deploy/translator
    or begin
        echo "{{ fail }} Building {{ TRANSLATOR_SOURCE_IMAGE }} failed." >&2
        exit 1
    end
    set -l commits (podman run --rm --entrypoint cat {{ TRANSLATOR_SOURCE_IMAGE }} /app/SERVER_COMMIT /app/TRANSLATORS_COMMIT)
    echo "{{ ok }} Built {{ TRANSLATOR_SOURCE_IMAGE }} (server $commits[1], translators $commits[2])." >&2

# Qdrant, MinerU and the translation server in one Podman pod, publishing only on loopback. Data lives in
# the named volumes QDRANT_VOLUME and MINERU_VOLUME (downloaded models), which
# services-down never deletes. On macOS the containerised MinerU runs on CPU; to
# use the Apple GPU, start the pod with tier `none` (Qdrant only) and run
# `just mineru-serve` natively.
[doc("Start Qdrant, MinerU and the translation server in the services pod (tier: flash|basic|standard|advanced, or none without MinerU; MinerU's documents parsed at once)")]
[group("services")]
[script("fish")]
services-up tier="standard" concurrency="1":
    set -l pod {{ SERVICES_POD }}
    set -l tier {{ tier }}
    if not contains -- $tier flash basic standard advanced none
        echo "{{ fail }} Unknown tier '$tier'; expected flash, basic, standard, advanced or none." >&2
        exit 2
    end
    podman pod exists $pod
    set -l exists_status $status
    if test $exists_status -eq 0
        echo "{{ fail }} Pod $pod already exists; services-up never replaces it." >&2
        echo "{{ hint }} Remove it first with 'just services-down' (the volumes are retained)." >&2
        exit 1
    end
    if test $exists_status -ne 1
        echo "{{ fail }} Could not inspect pod $pod (podman exit $exists_status)." >&2
        exit $exists_status
    end
    if not contains -- {{ TRANSLATOR_FROM }} image source
        echo "{{ fail }} Unknown TRANSLATOR_FROM '{{ TRANSLATOR_FROM }}'; expected image or source." >&2
        exit 2
    end
    if test {{ TRANSLATOR_FROM }} = source; and not podman image exists {{ TRANSLATOR_IMAGE }}
        echo "{{ progress }} Image {{ TRANSLATOR_IMAGE }} is missing; building it once." >&2
        {{ just_executable() }} --justfile {{ justfile() }} TRANSLATION_SERVER_REF={{ TRANSLATION_SERVER_REF }} translator-image
        or exit 1
    end
    set -l publish --publish 127.0.0.1:{{ QDRANT_PORT }}:6333 --publish 127.0.0.1:{{ QDRANT_GRPC_PORT }}:6334 --publish 127.0.0.1:{{ TRANSLATOR_PORT }}:1969
    if test $tier != none
        if not podman image exists {{ MINERU_IMAGE }}
            echo "{{ progress }} Image {{ MINERU_IMAGE }} is missing; building it once." >&2
            {{ just_executable() }} --justfile {{ justfile() }} MINERU_VERSION={{ MINERU_VERSION }} MINERU_IMAGE={{ MINERU_IMAGE }} mineru-image
            or exit 1
        end
        set -a publish --publish {{ MINERU_HOST }}:{{ MINERU_PORT }}:8000
    end
    podman pod create --name $pod --infra-name $pod-infra $publish >/dev/null
    or exit 1
    podman run --detach --pod $pod --name $pod-qdrant --volume {{ QDRANT_VOLUME }}:/qdrant/storage docker.io/qdrant/qdrant:v{{ QDRANT_VERSION }} >/dev/null
    or begin
        podman pod rm --force $pod >/dev/null
        echo "{{ fail }} Could not start Qdrant; removed pod $pod." >&2
        exit 1
    end
    podman run --detach --pod $pod --name $pod-translator {{ TRANSLATOR_IMAGE }} >/dev/null
    or begin
        podman pod rm --force $pod >/dev/null
        echo "{{ fail }} Could not start the translation server; removed pod $pod." >&2
        exit 1
    end
    if test $tier != none
        podman run --detach --pod $pod --name $pod-mineru --volume {{ MINERU_VOLUME }}:/mineru {{ MINERU_PODMAN_ARGS }} {{ MINERU_IMAGE }} --host 0.0.0.0 --port 8000 --tier $tier --concurrency {{ concurrency }} --task-timeout {{ MINERU_TASK_TIMEOUT }} >/dev/null
        or begin
            podman pod rm --force $pod >/dev/null
            echo "{{ fail }} Could not start MinerU; removed pod $pod." >&2
            exit 1
        end
    end
    set -l started "Qdrant 127.0.0.1:{{ QDRANT_PORT }}/{{ QDRANT_GRPC_PORT }}, translation server 127.0.0.1:{{ TRANSLATOR_PORT }}"
    if test $tier != none
        set started "$started, MinerU $tier ({{ concurrency }} at once) {{ MINERU_HOST }}:{{ MINERU_PORT }}"
    end
    echo "{{ ok }} Started pod $pod ($started)." >&2
    echo "{{ hint }} Wait for readiness with 'just services-ready'." >&2

[doc("Wait until Qdrant, the translation server (and MinerU, if the pod runs it) answer")]
[group("services")]
[script("fish")]
services-ready attempts="300":
    set -l attempts {{ attempts }}
    # `fail:` URLs must answer with a success status; `any:` URLs with any HTTP
    # status (the translation server answers 404 on /).
    set -l urls fail:http://127.0.0.1:{{ QDRANT_PORT }}/readyz
    if podman container exists {{ SERVICES_POD }}-translator
        set -a urls any:http://127.0.0.1:{{ TRANSLATOR_PORT }}/
    end
    if podman container exists {{ SERVICES_POD }}-mineru
        set -a urls fail:http://{{ MINERU_HOST }}:{{ MINERU_PORT }}/v1/health
    end
    for entry in $urls
        set -l mode (string split --max 1 : $entry)[1]
        set -l url (string split --max 1 : $entry)[2]
        set -l check --silent --show-error --max-time 2 --output /dev/null
        if test $mode = fail
            set -a check --fail
        end
        set -l ready 0
        for attempt in (seq 1 $attempts)
            if curl $check $url >/dev/null 2>&1
                set ready 1
                break
            end
            sleep 1
        end
        if test $ready -eq 0
            echo "{{ fail }} $url was not ready after $attempts attempt(s)." >&2
            echo "{{ hint }} Inspect the containers with 'just services-logs'." >&2
            exit 1
        end
        echo "{{ ok }} Ready: $url" >&2
    end

[doc("Show the services pod logs (container: qdrant|mineru|translator, default all)")]
[group("services")]
[script("fish")]
services-logs container="" follow="true":
    set -l args --names
    if test "{{ follow }}" = true
        set -a args --follow
    end
    if test -n "{{ container }}"
        set -a args --container {{ SERVICES_POD }}-{{ container }}
    end
    podman pod logs $args {{ SERVICES_POD }}

[doc("Stop and remove the services pod (the data and model volumes are retained)")]
[group("services")]
[script("fish")]
services-down:
    set -l pod {{ SERVICES_POD }}
    podman pod exists $pod
    set -l exists_status $status
    if test $exists_status -eq 1
        echo "{{ hint }} Pod $pod is already absent." >&2
        exit 0
    end
    if test $exists_status -ne 0
        echo "{{ fail }} Could not inspect pod $pod (podman exit $exists_status)." >&2
        exit $exists_status
    end
    # Stops and removes the containers; named volumes are never removed.
    podman pod rm --force --time 10 $pod >/dev/null
    or exit 1
    echo "{{ ok }} Removed pod $pod (Qdrant, MinerU, translation server); volumes {{ QDRANT_VOLUME }} and {{ MINERU_VOLUME }} retained." >&2
