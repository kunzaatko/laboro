# ZoteroMCP

ZoteroMCP is a Rust application that serves Zotero research workflows over MCP
and can index the PDFs of a Zotero library into Qdrant for semantic search.

- `zotero-mcp mcp` serves Zotero read/write tools and `zotero_semantic_search`
  over stdio.
- `zotero-mcp index extract | sync | rebuild` parses PDFs with a MinerU server,
  chunks them, embeds the chunks with an OpenAI-compatible endpoint (for
  example Ollama) and writes them to one Qdrant collection.

Qdrant is the only index state; there is no local database. Reruns converge, so
an interrupted `index sync` is simply run again. See
[`ARCHITECTURE.md`](ARCHITECTURE.md) for the design.

## Quick start for testers

### Prerequisites

- **Zotero 7+** running, with the local API enabled (Settings > Advanced >
  "Allow other applications on this computer to communicate with Zotero").
- **Qdrant**: `just qdrant-start` (Podman; gRPC on `localhost:6334`), then
  `just qdrant-ready`.
- **MinerU 4.x API server**: `just mineru-serve` runs a pinned server in the
  foreground on `127.0.0.1:8000` (needs [`uv`](https://docs.astral.sh/uv/)).
  The default `flash` tier runs on CPU. The first parse loads models, and CPU
  parsing takes minutes per paper. The `basic` and `standard` tiers (`just
  mineru-serve standard`, and `tier = "standard"` in the config) give LaTeX
  equations. Parsed results are cached, so each PDF is parsed once.
- **Ollama** with an embedding model, for example
  `ollama pull qwen3-embedding:0.6b`.
- Stable Rust (minimum 1.94, edition 2024), [`just`](https://github.com/casey/just).
  Build with `just build-release` or install with `cargo install --path .`.

### Configuration

The configuration file is optional for `[zotero]`, `[mineru]`, `[qdrant]`, but
`[embedding]` must be configured for indexing and search. Put it at the platform
default path (macOS:
`~/Library/Application Support/dev.zotero-mcp.zotero-mcp/config.toml`; Linux:
`~/.config/zotero-mcp/config.toml`) or pass `--config PATH`:

```toml
[zotero]
library_type = "users"
library_id = "0"                       # 0 = the local library
local_base_url = "http://localhost:23119/api/"
web_base_url = "https://api.zotero.org"
api_key_env = "ZOTERO_API_KEY"         # name of the env var; only needed for web access/writes

[storage]
# cache_dir = "/path/to/cache"         # default: platform cache dir; holds MinerU ZIPs and index.lock

[mineru]
url = "http://127.0.0.1:8000"
tier = "flash"                         # flash | basic | standard | advanced
ocr_mode = "auto"                      # auto | txt | ocr
timeout_seconds = 1800                 # per PDF
poll_interval_ms = 1000
# api_key_env = "MINERU_API_KEY"

[embedding]
base_url = "http://localhost:11434/v1" # Ollama's OpenAI-compatible endpoint
model = "qwen3-embedding:0.6b"
batch_size = 32
query_prefix = "Instruct: Given a search query, retrieve relevant passages from research papers\nQuery: "
# document_prefix = ""
# dimensions = 1024
# api_key_env = "OPENAI_API_KEY"

[qdrant]
url = "http://localhost:6334"          # gRPC
collection = "zotero"                  # one collection per configuration file
# api_key_env = "QDRANT_API_KEY"
```

Configuration holds environment variable **names** for secrets, never the
secrets. Changing the embedding model, its prefixes or the MinerU tier changes
every fingerprint, so the next `index sync` re-indexes. To compare two models,
use two config files with different `[qdrant].collection`.

### Index

Selectors are repeatable and form a union. `--collection` takes an exact
Zotero collection name and includes its subcollections. `--item` takes an item
key or an exact title. Only PDF attachments (`application/pdf`) are indexed.

```bash
# See what would happen; reads Zotero, the cache and Qdrant only.
zotero-mcp index sync --item ABCD1234 --dry-run

# Index one collection, then the whole library.
zotero-mcp index sync --collection "Thesis"
zotero-mcp index sync --all

# Only parse PDFs into the cache (needs MinerU, not Ollama or Qdrant).
zotero-mcp index extract --all

# Recreate the collection (for example after changing embedding dimensions) and re-sync.
zotero-mcp index rebuild
```

Only `sync --all` removes points of PDFs that left the library; it refuses to
remove more than half of the indexed attachments (and more than 10) without
`--force`. One writing index command runs at a time (an advisory lock in the
cache directory). Progress is printed per attachment on stderr, and the exit
status is non-zero if any attachment failed.

If you used an earlier build, the old `state.sqlite` (on macOS under
`~/Library/Application Support/dev.zotero-mcp.zotero-mcp/zotero-mcp/`) is no
longer read and can be deleted, and old cached MinerU results are ignored.

### Use from an MCP client

Claude Code:

```bash
claude mcp add zotero -- zotero-mcp mcp
```

Any other client that takes a JSON config:

```json
{
  "mcpServers": {
    "zotero": {
      "command": "zotero-mcp",
      "args": ["mcp"]
    }
  }
}
```

Add `"--config", "/path/to/config.toml"` to `args` for a non-default config.

`zotero_semantic_search` accepts:

- `query` (required, a sentence or question) and `limit` (1-50, default 10);
- filters, combined with AND: `item_keys`, `item_types`, `tags` (any of),
  `collection_key`, `creator` (full-text on names), `year_from`, `year_to`;
- `include_bibliography` (default false): reference lists are excluded unless
  set.

Each hit has `score`, `item_key`, `title`, `creators`, `year`, `item_type`,
`attachment_key`, `heading_path`, `pages` and `text`, so it can be cited and
then fetched with `zotero_get_items`. Chunks indexed before the bibliography
marker existed are re-indexed by the next `index sync`. Hits also carry
`resources`: page and image URIs readable through MCP `resources/read`.

The server sends usage instructions on initialize and serves MCP resources:
`zotero://docs/semantic/point-schema`, `zotero://docs/semantic/filtering`,
`zotero://docs/zotero/item-types` (and `.../{item_type}/fields`) document the
index and Zotero fields; `zotero://items/{item_key}/abstract` and
`zotero://attachments/{attachment_key}/{document,pages/{page},images/{name}}`
serve extracted content from the MinerU cache only (they never extract; run
`index sync --item <key>` first).

### Feedback wanted

- **Retrieval quality**: do the top hits answer your questions? Which queries
  fail, and does your embedding model or `query_prefix` change that?
- **Speed**: parsing time per PDF for your tier and hardware, embedding time,
  and how long a full sync takes.
- **Missing filters**: what would you want to narrow a search by that is not
  in the list above (for example attachment, section, or date added)?

## Development

```bash
just setup-dev   # .env + pre-commit hooks
just build
just test
```

See [Contributing](CONTRIBUTING.md) for tool setup, tests and the release
workflow.

## Project map

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — data flow, module boundaries and
  invariants
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — development, testing and release
  guidance
- [`AGENTS.md`](AGENTS.md) — repository instructions for coding agents
- `openspec/` — approved and active capability designs and specifications
