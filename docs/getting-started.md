---
icon: lucide/rocket
---

# Getting started

This page takes you from nothing to a searchable collection: install Laboro,
start the services it talks to, write a configuration, index, and connect an MCP
client.

## Prerequisites

| Component | Needed for | Notes |
|---|---|---|
| **Zotero 7+**, running | everything | Enable the local API: *Settings > Advanced > "Allow other applications on this computer to communicate with Zotero"*. |
| **Qdrant 1.20 or newer** | indexing, search | BM25 vectors use Qdrant's server-side inference; Laboro is tested against 1.20.3. |
| **MinerU 4.x API server** | indexing | Parses the PDFs. Laboro is only an HTTP client; it never starts the server. The `justfile` pins 4.4.6. |
| **An OpenAI-compatible embedding endpoint** | indexing, dense search | For example Ollama: `ollama pull qwen3-embedding:0.6b`. |
| **A Zotero API key** | web writes only | Reads are local, and so are writes to a running Zotero 10; older or closed Zotero writes go through the web API. See [Where writes go](mcp-clients.md#where-writes-go). |

The MCP server alone (the native Zotero tools) needs only Zotero.

## Install

=== "Homebrew"

    ```bash
    brew install kunzaatko/tap/laboro
    ```

    The formula also installs shell completions; for other installs see
    [Shell completions](cli.md#shell-completions).

=== "Shell installer (macOS, Linux)"

    ```bash
    curl --proto '=https' --tlsv1.2 -LsSf https://github.com/kunzaatko/laboro/releases/latest/download/laboro-installer.sh | sh
    ```

=== "PowerShell installer (Windows)"

    ```powershell
    powershell -ExecutionPolicy Bypass -c "irm https://github.com/kunzaatko/laboro/releases/latest/download/laboro-installer.ps1 | iex"
    ```

=== "Cargo"

    ```bash
    cargo install laboro
    ```

    Needs stable Rust 1.94 or newer.

=== "From source"

    ```bash
    git clone https://github.com/kunzaatko/laboro.git
    cd laboro
    cargo install --path .     # or: just build-release
    ```

Prebuilt binaries for macOS (Apple silicon and Intel), Linux (x86_64 and
aarch64, glibc and musl) and Windows (x86_64) are attached to every
[GitHub release](https://github.com/kunzaatko/laboro/releases). The shell and
PowerShell installers place `laboro` in Cargo's bin directory
(`~/.cargo/bin`) and also install `laboro-update`, which updates it to the
latest release.

Check the installation:

```bash
laboro --help
```

!!! tip "Upgrading from `zotero-mcp`"

    Laboro was called `zotero-mcp` before version 0.3. Move your configuration
    file to one of the [configuration paths](configuration.md#where-laboro-looks),
    move the cache from `~/Library/Caches/dev.zotero-mcp.zotero-mcp/zotero-mcp`
    to `~/Library/Caches/laboro` so parsed PDFs are not parsed again, and change
    `zotero-mcp mcp` to `laboro mcp` in your MCP client configuration.

## Start Qdrant and MinerU

### With the services pod

A checkout of the repository has [`just`](https://github.com/casey/just)
recipes that run the pinned Qdrant, MinerU and Zotero translation server in one
[Podman](https://podman.io) pod named `laboro`, published on loopback only:

| Service | Address |
|---|---|
| Qdrant REST | `127.0.0.1:6333` |
| Qdrant gRPC (what Laboro uses) | `127.0.0.1:6334` |
| MinerU API | `127.0.0.1:8000` |
| Zotero translation server (for [adding items](items.md)) | `127.0.0.1:1969` |

```bash
just services-up            # tier: flash | basic | standard (default) | advanced | none
just services-ready         # wait for Qdrant /readyz, MinerU /v1/health and the translation server
just services-logs mineru   # follow one container's logs (qdrant | mineru | translator; default all)
just services-down          # remove the pod; the volumes are kept
```

- The first `services-up` builds the MinerU image (`just mineru-image`, about
  1 GB). MinerU publishes no CPU image, so it is built from
  `deploy/mineru/Containerfile`.
- The models (about 1.4 GB) are downloaded on first use into the volume
  `laboro-mineru-models`; Qdrant's data lives in `laboro-qdrant-data`.
  `services-down` never deletes either volume.
- `services-up` refuses to replace a running pod. To change the tier, run
  `services-down` first.
- Ports, the pod name and the volume names are `justfile` variables, so a
  second pod can run next to the first, for example
  `just SERVICES_POD=laboro-test QDRANT_PORT=7333 QDRANT_GRPC_PORT=7334 MINERU_PORT=8001 services-up flash`.

!!! warning "Memory in the Podman machine"

    The `standard` and `advanced` tiers load a 1.2B vision-language model
    through llama.cpp, which does not fit a Podman machine with 2 GB of memory.
    Give the machine more (`podman machine set --memory`, the machine must be
    stopped) or choose `flash` or `basic`.

### With the Apple GPU (macOS)

A container on macOS cannot use the Apple GPU, so the containerised MinerU runs
on CPU. For GPU speed, run Qdrant alone in the pod and MinerU natively:

```bash
just services-up none        # Qdrant and the translation server, no MinerU
just mineru-serve standard   # MinerU in the foreground on 127.0.0.1:8000 (needs uv)
```

`mineru-serve` runs the pinned server through
[`uvx`](https://docs.astral.sh/uv/); the first start downloads Python, MinerU
and its models. `just mineru-ready` checks either server's health endpoint.
`mineru-serve` and `services-up` take a second argument, the number of
documents MinerU parses at once (its `--concurrency`, default 1), for example
`just mineru-serve standard 2`; see [Concurrency](indexing.md#concurrency).

On Linux with an NVIDIA GPU, build the image with `just mineru-image '[torch]'`
and pass the GPU through with `MINERU_PODMAN_ARGS` (see the `justfile`).

#### The translation server image

On arm64 hosts (Apple Silicon, arm64 Linux) the pod runs upstream's prebuilt
translation server image (`zotero/translation-server` 2.0.6) by default. It is
published for linux/arm64 only, so on any other host (amd64) `services-up`
builds the server from source on first use instead; that first start takes a
couple of minutes longer. The prebuilt image's translators date from January
2025, so when a site's lookups fail because its translator has changed since,
build from source on arm64 too:

```bash
just translator-image                         # pinned server commit and the translators it pins
just translator-image master                  # the same, with the newest zotero/translators
LABORO_TRANSLATOR_FROM=source just services-up  # run the built image (built on first use if missing)
```

The build takes about two minutes and needs network access; the container
then starts offline and runs exactly the commits it was built from (the build
prints them). Rerun `just translator-image master` to pick up newer
translators, then `just services-down && LABORO_TRANSLATOR_FROM=source just
services-up`.

### Without the repository

The recipes are conveniences; any Qdrant and MinerU will do. The equivalent
commands are:

```bash
podman run -d --name qdrant -p 127.0.0.1:6333:6333 -p 127.0.0.1:6334:6334 \
  -v laboro-qdrant-data:/qdrant/storage docker.io/qdrant/qdrant:v1.20.3
uvx --python 3.12 --from "mineru==4.4.6" mineru-api --host 127.0.0.1 --port 8000 --tier standard
podman run -d --name translation-server -p 127.0.0.1:1969:1969 docker.io/zotero/translation-server:2.0.6
# or, on amd64 or for newer translators, from a checkout: podman build -t laboro-translator \
#   --build-arg TRANSLATION_SERVER_REF=<commit> deploy/translator
```

The translation server is needed only for [adding and enriching items](items.md).

### The MinerU tier

The tier trades parsing time for equation and table quality. Set it with
`[mineru].tier`; the server's `--tier` is the ceiling.

| Tier | Equations | Time per page (Apple silicon GPU) | Use for |
|---|---|---|---|
| `flash` | images only, no text | 1-13 s | equation-free corpora, CPU-only machines |
| `basic` | LaTeX, token-spaced | 7-55 s | |
| `standard` (default) | clean LaTeX with equation numbers, tables | 8-42 s | math and science papers, books, scans |
| `advanced` | like `standard`, a few more equations | 24-78 s | |

Parsed results are cached, so each PDF is parsed once per tier. Keep
`ocr_mode = "auto"`: it picks OCR for scans and books by itself. The full
measurements are on the [Benchmarks](benchmarks.md#mineru-tiers) page.

## Configure

Write a configuration file with every key and its default, then edit it:

```bash
mkdir -p ~/.config/laboro
laboro config init > ~/.config/laboro/config.toml
laboro config path          # which file is loaded, and the cache directory
```

The defaults expect Zotero's local API, MinerU on `127.0.0.1:8000`, Qdrant on
`localhost:6334` and Ollama with `qwen3-embedding:0.6b`. The generated file
defines one index, `main` (collection `laboro_main`), with a dense `body`
vector, a BM25 `keywords` vector and a dense `paper` vector per item, and the
retrieval profiles `hybrid`, `papers` and `notation`. If that is your setup, it
works as it is. See [Configuration](configuration.md) for
every option.

## Index

```bash
# Is everything reachable, and how much is indexed? Read-only.
laboro index status

# What would happen for one collection? Reads only.
laboro index sync --collection "Thesis" --dry-run

# Index it, then the whole library.
laboro index sync --collection "Thesis"
laboro index sync --all
```

The first sync of a large library takes hours at the `standard` tier, because
every PDF is parsed; later syncs only process what changed. If a sync is
interrupted, run it again. See [Indexing](indexing.md).

## Connect an MCP client

For Claude Code:

```bash
claude mcp add zotero -- laboro mcp
```

Other clients are on the [MCP clients](mcp-clients.md) page. Then ask your
assistant a question about your papers; it will call `zotero_semantic_search`
and cite the passages it finds by item key and page.
