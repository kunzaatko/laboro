# Laboro

*Laboro* is Latin for "I work". It does the laborious part of research
with a Zotero library: reading the papers, indexing them, and finding the
passage you need.

Laboro is a Rust application that serves Zotero research workflows over MCP
and can index the PDFs of a Zotero library into Qdrant for semantic search.

- `laboro mcp` serves Zotero read/write tools and `zotero_semantic_search`
  over stdio.
- `laboro index extract | sync | rebuild` parses PDFs with a MinerU server,
  chunks them along their structure (sections, equations with their context,
  theorems, tables, figures), embeds the chunks with an OpenAI-compatible
  endpoint (for example Ollama) and writes them to one Qdrant collection.
  `index eval` measures retrieval quality for your own query set.

Qdrant is the only index state; there is no local database. Reruns converge, so
an interrupted `index sync` is simply run again. See
[`ARCHITECTURE.md`](ARCHITECTURE.md) for the design.

## Quick start for testers

### Prerequisites

- **Zotero 7+** running, with the local API enabled (Settings > Advanced >
  "Allow other applications on this computer to communicate with Zotero").
- **Qdrant 1.20 or newer**: `just qdrant-start` (Podman; gRPC on
  `localhost:6334`), then `just qdrant-ready`. Keyword and hybrid search need
  1.20; with an older server set `[search].mode = "dense"`.
- **MinerU 4.x API server**: `just mineru-serve` runs a pinned server in the
  foreground on `127.0.0.1:8000` (needs [`uv`](https://docs.astral.sh/uv/)).
  The first parse loads models. Parsed results are cached, so each PDF is
  parsed once. Choosing a tier (`tier` in `[mineru]`; `just mineru-serve
  <tier>` sets the server's ceiling):

  | Tier | Equations | Time per page (Apple silicon GPU) | Use for |
  |---|---|---|---|
  | `flash` | images only, no text | 1-13 s | equation-free corpora, CPU-only machines |
  | `basic` | LaTeX, token-spaced | 7-55 s | |
  | `standard` (default) | clean LaTeX with equation numbers, tables | 8-42 s | math and science papers, books, scans |
  | `advanced` | like `standard`, a few more equations | 24-78 s | |

  Keep `ocr_mode = "auto"`: it picks OCR for scans and books by itself. With
  `ocr_mode = "txt"` a scanned PDF yields no text, and sync reports it as
  failed.
- **Ollama** with an embedding model, for example
  `ollama pull qwen3-embedding:0.6b`.
- Stable Rust (minimum 1.94, edition 2024), [`just`](https://github.com/casey/just).
  Build with `just build-release` or install with `cargo install --path .`.

### Configuration

The configuration file is optional for `[zotero]`, `[mineru]`, `[qdrant]`, but
`[embedding]` must be configured for indexing and search. Laboro loads the
first file that exists of `~/.config/laboro/config.toml` (or
`$XDG_CONFIG_HOME/laboro/config.toml`) and the platform configuration directory
(macOS: `~/Library/Application Support/laboro/config.toml`). `--config PATH`
loads another file. The MinerU results and the index lock live in the cache
directory (macOS: `~/Library/Caches/laboro`; Linux: `~/.cache/laboro`).

If you used `zotero-mcp` before, move your configuration to one of these paths
and the cache from `~/Library/Caches/dev.zotero-mcp.zotero-mcp/zotero-mcp` to
`~/Library/Caches/laboro`, so parsed PDFs are not parsed again, and change
`zotero-mcp mcp` to `laboro mcp` in your MCP client configuration.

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
tier = "standard"                      # flash | basic | standard | advanced
ocr_mode = "auto"                      # auto | txt | ocr
timeout_seconds = 1800                 # per PDF
poll_interval_ms = 1000
# api_key_env = "MINERU_API_KEY"

[chunking]                             # all optional; defaults shown
# drop = ["header", "footer", "page_number", "aside_text", "index"]  # MinerU block types to discard
# bibliography = "flag"                # flag (searchable with include_bibliography) | drop
# target_chars = 1600                  # pack units up to this size (about 400 tokens)
# max_chars = 3200                     # split units above this size
# min_chars = 300                      # merge a short section tail into the previous chunk

[embedding]
base_url = "http://localhost:11434/v1" # Ollama's OpenAI-compatible endpoint
model = "qwen3-embedding:0.6b"
batch_size = 32
query_prefix = "Instruct: Given a question about a scientific or mathematical text, retrieve passages that answer it\nQuery: "
# document_prefix = ""                 # Qwen3: leave empty; nomic-embed-text: "search_document: "
# embed_parts = ["title", "headings", "enrichment"]  # also: "references"
# dimensions = 1024
# api_key_env = "OPENAI_API_KEY"

# [enrichment]                         # optional LLM annotations; off unless present
# base_url = "http://localhost:11434/v1"
# model = "gemma4:e2b"                 # any OpenAI-compatible chat model
# targets = ["context", "equations"]   # also: "tables", "figures"
# window_chars = 6000                  # section text given to the model for context
# timeout_seconds = 120

[qdrant]
url = "http://localhost:6334"          # gRPC
collection = "zotero"                  # one collection per configuration file
# api_key_env = "QDRANT_API_KEY"

[search]
mode = "hybrid"                        # dense | hybrid | keyword (see below)
# fusion = "rrf"                       # hybrid only: rrf | dbsf
# rrf_k = 60                           # rrf only; Qdrant's default when unset
# candidates = 50                      # per branch before fusion, 1-1000
# keyword_language = "english"         # BM25 stemming and stopwords; "none" disables both
# keyword_stopwords = ["mathbf", ...]  # extra stopwords; default: LaTeX markup commands
```

Search modes (`[search].mode`, overridable per call):

- `dense`: nearest chunks by embedding similarity. Best for questions and
  paraphrases; works on any Qdrant version.
- `keyword`: BM25 over the exact words of the chunk text. Best for symbols,
  identifiers and exact terms (`g_ij`, a formula name); it does not call the
  embedding endpoint.
- `hybrid` (default): both, fused by reciprocal rank fusion (`fusion = "rrf"`)
  or distribution-based score fusion (`"dbsf"`).

On a 48-query set over seven math and science papers:

| Mode | recall@10 | MRR |
|---|---|---|
| `dense` | 0.917 | 0.762 |
| `keyword` | 0.979 | 0.802 |
| `hybrid` | 1.000 | 0.802 |

Hybrid recovered notation, equation and figure queries that dense search missed. It also never did worse than dense for any kind of query.

The BM25 index on `chunk.text` is created by `index sync`, also on collections
indexed before it existed, and without re-indexing any point. Changing
`keyword_language` or `keyword_stopwords` re-declares it on the next sync.
`index eval --mode M` measures one mode against the same collection.

Configuration holds environment variable **names** for secrets, never the
secrets. Changing the MinerU tier or OCR mode, any `[chunking]` option, the
embedding model, `document_prefix`, `embed_parts` or the enrichment settings
changes every fingerprint, so the next `index sync` re-indexes. MinerU results
and enrichment outputs are cached, so only what changed is recomputed. To
compare two setups, use two config files with different `[qdrant].collection`
and run `index eval` on both.

How documents are chunked:

- Running headers, footers, page numbers, margin notes and book indexes are
  dropped. Footnotes are attached to the text of their page. Paragraphs
  continued on the next page are joined.
- Sections never share a chunk. Heading depth comes from the numbering
  (`2.1` is under `2`).
- Display equations are kept as LaTeX, together with the sentence that
  introduces them and the "where …" sentence that defines their symbols.
- Theorems, lemmas, definitions and their proofs, lists and code stay whole
  when they fit.
- Tables become Markdown with their caption; figures become caption chunks.
  Neither splits the text around it.
- In-text references such as "Eq. (3)", "Figure 2" or "Table 1" are resolved
  within the document and returned on hits as `references`.

Enrichment asks a chat model for one or two sentences per chunk. These say
where the chunk sits in the paper (`context`) and what its equations compute
(`equations`). They are embedded with the chunk but never shown as its text.
It costs one model call per chunk and target. Outputs are cached in
`<cache_dir>/enrichment`.

Enrichment is off by default. With the default hybrid search it did not
measurably help on a 48-query set over seven math and science papers:

| Enrichment (hybrid search) | recall@1 | recall@10 | MRR | Indexing time, 7 papers |
|---|---|---|---|---|
| none | 0.667 | 1.000 | 0.802 | – |
| `equations`, `gemma4:e2b` | 0.646 | 1.000 | 0.791 | 13 min |
| `equations`, `gemma4:latest` | 0.667 | 1.000 | 0.798 | 23 min |
| `context`, `gemma4:e2b` | 0.688 | 1.000 | 0.810 | 124 min |

One query moves recall@1 by 0.021, so these differences are within noise.
With `search.mode = "dense"`, enrichment found a few more symbol-heavy
equations but ranked first-place passages lower; keyword search now finds
those equations without it.

Try it when your library has passages that hybrid search still misses, and
check the effect with `index eval` before paying the indexing time.

### Index

Selectors are repeatable and form a union. `--collection` takes an exact
Zotero collection name and includes its subcollections. `--item` takes an item
key or an exact title. Only PDF attachments (`application/pdf`) are indexed.

```bash
# See what would happen; reads Zotero, the cache and Qdrant only.
laboro index sync --item ABCD1234 --dry-run

# Index one collection, then the whole library.
laboro index sync --collection "Thesis"
laboro index sync --all

# Only parse PDFs into the cache (needs MinerU, not Ollama or Qdrant).
laboro index extract --all

# Recreate the collection (for example after changing embedding dimensions) and re-sync.
laboro index rebuild

# Measure retrieval: recall@1/5/10/20 and MRR for a query file (read-only).
laboro index eval --queries my-queries.toml
```

A query file lists questions with the item or attachment and the page that
answers them:

```toml
[[query]]
text = "How is the phase of the illumination pattern estimated?"
attachment_key = "ABCD1234"   # or item_key
pages = [3]                   # 1-based; a hit on any of these pages counts
contains = "phase"            # optional substring the passage must contain
kind = "equation"             # optional label; recall@10 is reported per kind
```

Only `sync --all` removes points of PDFs that left the library; it refuses to
remove more than half of the indexed attachments (and more than 10) without
`--force`. One writing index command runs at a time (an advisory lock in the
cache directory). Progress is printed per attachment on stderr, and the exit
status is non-zero if any attachment failed.

### Use from an MCP client

Claude Code:

```bash
claude mcp add zotero -- laboro mcp
```

Any other client that takes a JSON config:

```json
{
  "mcpServers": {
    "zotero": {
      "command": "laboro",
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
  set;
- `mode` (`dense`, `hybrid` or `keyword`, default `[search].mode`).

Each hit has `score` (cosine similarity, BM25 score or fused score, by mode;
comparable only within one response), `item_key`, `title`, `creators`, `year`, `item_type`,
`attachment_key`, `heading_path`, `pages` and `text`, so it can be cited and
then fetched with `zotero_get_items`. Hits whose text cites an equation,
figure or table elsewhere in the document carry it in `references` (LaTeX or
caption, with its page). Chunks indexed before the bibliography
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
  fail, and does your embedding model, `query_prefix`, chunk size or
  enrichment change that? An `index eval` query file of your failures is the
  most useful feedback.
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
