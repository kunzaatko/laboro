---
icon: lucide/settings
---

# Configuration

Laboro reads one TOML file. Without any file, the built-in defaults apply and
the native Zotero tools work against the local library. Indexing and semantic
search need named tables that have no default: at least one embedding endpoint,
the vectors to compute, an index (a Qdrant collection) and a retrieval profile.
`laboro config init` writes a working set of them.

## Create the file

```bash
mkdir -p ~/.config/laboro
laboro config init > ~/.config/laboro/config.toml
```

`laboro config init` prints the [annotated sample](#the-annotated-sample) below:
every key with its default, and one endpoint, three vectors, one index and three
retrieval profiles to start from. `laboro config path` prints the file that would be
loaded (or, when none exists, every path it looked at) and the cache directory:

```bash
laboro config path
laboro --config ./test.toml config path
laboro config path --json   # {config_file, exists, candidates, cache_dir}
```

The configuration is strict: an unknown key or a value of the wrong type is an
error that names the key, not a silent default. A key an earlier release
accepted names the release that removed it and what replaces it.
`laboro config check` loads the file without contacting any service and prints
`ok` or the error.

## Where Laboro looks

The first source that applies wins:

1. `--config PATH`, a global option of every command. The file must exist.
2. `$LABORO_CONFIG_DIR/config.toml`, when `LABORO_CONFIG_DIR` is set. Only this
   directory is searched; when the file is missing, the built-in defaults
   apply.
3. `$XDG_CONFIG_HOME/laboro/config.toml`, or `~/.config/laboro/config.toml`
   when `XDG_CONFIG_HOME` is unset, empty or relative.
4. The platform configuration directory:

    | Platform | Path |
    |---|---|
    | macOS | `~/Library/Application Support/laboro/config.toml` |
    | Linux | `~/.config/laboro/config.toml` (the same as step 3) |
    | Windows | `%APPDATA%\laboro\config.toml` |

If no file is found, the built-in defaults apply.

## The cache directory

The cache directory holds the MinerU result ZIPs (`mineru/`), the enrichment
outputs (`enrichment/`), the embedding vectors (`embeddings/`), the index lock (`index.lock`), the translation-server
and open-access answers (`translator/`, see [Caching](items.md#caching)) and the
keys Zotero granted for local writes (`zotero-local-keys.json`, readable only by
you). It is chosen in this order:

1. `LABORO_CACHE_DIR`, when set;
2. `[storage].cache_dir` in the configuration file;
3. the platform cache directory: `~/Library/Caches/laboro` on macOS,
   `$XDG_CACHE_HOME/laboro` or `~/.cache/laboro` on Linux,
   `%LOCALAPPDATA%\laboro` on Windows.

Parsing PDFs is by far the slowest step of indexing, so keep this directory
when you rebuild an index, change the embedding model, or reinstall Laboro. The
embedding cache makes `index rebuild` and a second index with the same vectors
free of embedding requests.

## Environment variables

| Variable | Overrides | Notes |
|---|---|---|
| `LABORO_CONFIG_DIR` | the configuration search | Directory holding `config.toml`; only it is searched. `--config` still wins. |
| `LABORO_CACHE_DIR` | `[storage].cache_dir` and the platform default | |
| `ZOTERO_LOCAL_BASE_URL` | `[zotero].local_base_url` | |
| `ZOTERO_WEB_BASE_URL` | `[zotero].web_base_url` | |
| `ZOTERO_LIBRARY_ID` | `[zotero].library_id` | |
| `ZOTERO_LIBRARY_TYPE` | `[zotero].library_type` | `users` or `groups` |
| `LABORO_MCP_SCOPE` | nothing: the default of `laboro mcp --scope` | Comma-separated collections; see [Limiting to collections](mcp-clients.md#limiting-to-collections) |

The `ZOTERO_*` overrides apply on top of the file. An unset or empty variable
counts as absent, not as an empty value.

Secrets are separate: the configuration holds the **name** of the environment
variable that carries a key (`api_key_env`), never the key itself. Laboro reads
the value only where it builds the client that needs it, never logs or prints
it, and sends the MinerU key only to the configured MinerU server.

| Key | Default variable | Needed for |
|---|---|---|
| `[zotero].api_key_env` | `ZOTERO_API_KEY` | web reads and web writes |
| `[mineru].api_key_env` | none | a MinerU server behind a bearer token |
| `[embeddings.NAME].api_key_env` | none | hosted embedding endpoints, e.g. `OPENAI_API_KEY` |
| `[rerankers.NAME].api_key_env` | none | hosted rerankers, e.g. `OPENROUTER_API_KEY` |
| `[models.NAME].api_key_env` | none | hosted chat models (enrichment) |
| `[qdrant].api_key_env` | none | Qdrant Cloud or a secured server |

### Example: a test profile next to your library

`LABORO_CONFIG_DIR` and `LABORO_CACHE_DIR` keep two setups fully apart, for
example a test Zotero profile and your personal library. Give each its own
configuration directory, cache and Qdrant collections:

```bash
# ~/.config/laboro-test/config.toml sets [indexes.main].collection = "zotero_test"
# and the test profile's [zotero] library.
export LABORO_CONFIG_DIR=~/.config/laboro-test
export LABORO_CACHE_DIR=~/.cache/laboro-test

laboro config path          # shows the test file and cache
laboro index sync --all     # indexes the test library into its own collection
```

In a shell without these variables, `laboro` uses your normal configuration
and cache again. The variables also work in the `env` block of an MCP client's
server entry (see [MCP clients](mcp-clients.md)).

## Embedding endpoints, vectors and indexes

Three kinds of named tables describe what is indexed; [How it fits
together](concepts.md) shows how they connect. Names use lowercase letters,
digits, `-` and `_`.

### `[embeddings.NAME]`

An embedding endpoint. Several vectors can share one; it has one request limit,
however many vectors and indexes use it.

| Key | Meaning |
|---|---|
| `api` | `openai`: any OpenAI-compatible `/embeddings`. |
| `base_url` | Default Ollama's `http://localhost:11434/v1`. |
| `model` | The model name, or `{ id, cache_as }` (see [What re-indexes](#what-re-indexes)). |
| `dimensions` | Required. The vector size, sent to the endpoint, which must return vectors of that size. |
| `batch_size`, `concurrency` | Texts per request; requests in flight to this endpoint. |
| `query_prefix`, `document_prefix` | Put before queries and documents. |
| `api_key_env` | The environment variable holding the key. |
| `image` | `true` when the endpoint also embeds images, for `type = "image"` vectors. Default `false`. |
| `max_image_pixels` | The most image pixels one request may carry, for providers with a limit. Batches close before they pass it; an image over it alone gets no image vector, and the run notes it. JPEG, PNG, WebP and GIF. Default none. |
| `max_image_bytes` | The same for decoded image bytes, e.g. `20_971_520` for Cohere Embed on OpenRouter. Default none. |
| `max_input_tokens` | A chunk text over it (estimated at 2 characters per token) leaves out element descriptions, then its context note. Default none. |
| `price` | `{ input, image }` per million text and image tokens; see [Costs](indexing.md#costs). |

### `[vectors.NAME]`

One named vector of a point: what is embedded and how.

| Key | Meaning |
|---|---|
| `type` | `dense`: embedded with `embedding`. `bm25`: a sparse vector Qdrant computes from the text. `image`: each figure's image from the MinerU result, with `level = "figure"` and an endpoint with `image = true`; the query is embedded as text by the same endpoint, and it takes no text keys. |
| `embedding` | `dense` and `image`: an `[embeddings.NAME]`. |
| `level` | `chunk`, `document`, or `equation`, `figure`, `table` (below). |
| `language` | `bm25`: a lowercase Snowball language (default `english`), or `"none"` for no stemming and no stopwords. |
| `stopwords` | `bm25`: extra words to ignore. Default: LaTeX markup commands such as `mathbf` and `left`. |

By level:

- **`chunk`:**
  - `context` lists the lines put before the chunk text: `title`, `abstract`,
    `headings`, `enrichment`, `element_descriptions`, `references`, always in
    this order. Default none.
  - `element_descriptions` adds one line per described equation, figure and
    table of the chunk, from the enrichment targets `equations`, `figures` and
    `tables`.
  - `blocks` keeps only these MinerU block types of the chunk. Default: all kept
    types.
- **`equation`, `figure`, `table`:** one point per run of consecutive display
  equations, figure (MinerU `image` and `chart` blocks, panels joined with
  their labelled caption) or table of a PDF, linked to the chunk that holds it.
  - `parts` lists what is embedded, in order. `content` is the LaTeX, the
    captions, or the table with its caption; `description` is its LLM
    description from the enrichment target of its kind. Default
    `["content", "description"]`.
  - `context` lists the lines before it: `title`, `abstract`, `headings`, and
    `preceding`, the sentence before the element in its section (at most 300
    characters). Default none.
  - A dense equation vector must include `description`, since LaTeX alone
    embeds poorly; a BM25 vector may index the LaTeX alone.
  - An element without text (an image-only equation, a figure without a
    caption) gets no point.
  - A profile that searches element vectors returns their chunks (see
    [Search](search.md#equations-figures-and-tables)).
- **`document`:** one point per Zotero item, composed from `fields`: Zotero
  fields of the item (default `title` and `abstractNote`), plus `creators`,
  `year` and `tags`.

### `[indexes.NAME]`

One Qdrant collection.

| Key | Meaning |
|---|---|
| `collection` | Its name, unique across indexes. |
| `vectors` | The vectors its points carry; each point gets those of its level. |
| `chunking` | Overrides `[chunking]` keys for this index, e.g. `{ target_chars = 1000 }`. |

!!! note "Hosted endpoints see your papers"
    An embedding endpoint, chat model or reranker on a provider's server
    receives what it works on: the text of your papers' chunks and elements,
    their figures for image vectors and vision models, and your queries. Use
    local endpoints (Ollama, a local reranker) for papers that must not leave
    your machine.

`index sync` writes every index (or those given with `--index`). It parses
each PDF once, chunks and enriches it once per distinct chunking, and embeds a
text once per endpoint: indexes that share chunking and vector definitions
share the work. See [Search](search.md#retrieval-profiles) for `[retrieval]`
and `[rerankers]`.

## What re-indexes

Each attachment carries a fingerprint per index of everything that produced its
points there. Changing any of these changes the fingerprints, so the next
`index sync` re-indexes the affected attachments in the affected indexes:

- the MinerU `tier` or `ocr_mode`;
- any `[chunking]` option, or the index's `chunking` overrides;
- the definition of a chunk- or element-level vector of the index: its
  type, `context`, `blocks`, `parts`, BM25 `language` and `stopwords`, or its
  endpoint's `model`, `dimensions` or `document_prefix`;
- an enabled enrichment target, or its model's `model` or
  `reasoning_effort`, or its `window_chars` (and `region_chars`, for
  `context`); for `figures`, whether the model has `vision`;
- a new Laboro version that changes the chunker or the payload.

Document points have their own fingerprint, over the document-level vectors and
the item's metadata, so changing `fields` rewrites only them.

MinerU results, enrichment outputs and embeddings are cached by their own
inputs, so only what changed is recomputed: a new embedding model re-embeds but
does not re-parse, and adding a BM25 vector embeds nothing. Adding or removing a
vector, or changing a dense vector's size, changes the collection's schema:
`index sync` then fails with a message to run `laboro index rebuild --all
--index NAME`, which recreates the collection and fills it, mostly from the
caches.

The model name is part of the caches and fingerprints. To
switch between names of the same model (a cheaper `:flex` tier, a local copy)
without re-indexing, give it a cache name:
`model = { id = "deepseek-v4.1-flash:flex", cache_as = "deepseek-v4.1-flash" }`
in `[models.NAME]` or `[embeddings.NAME]`. Every endpoint with the same
`cache_as` (and, for embeddings, `dimensions`) shares the caches. The provider
(`base_url`) is never part of a cache key, so moving a model to another host
keeps its caches.

`cache_as` also keeps old results when you replace a model: name the new one
`{ id = "new-model", cache_as = "old-model" }` and its cached outputs are
reused; only new requests use the new model. A quantized local copy gives
close but not identical vectors.

Settings that do **not** re-index: `[retrieval]` (including `rrf_weights`),
`[rerankers]` (including `min_relevance` thresholds), `[usage]`, prices (every
`price` table), `query_prefix`, `batch_size`, `concurrency`, timeouts, and the parent item's
metadata (title, tags, collections), which sync updates on the points without
re-embedding.

To compare two setups, put both in one file as two indexes (or two vectors of
one index) and compare retrieval profiles over them with
[`index eval --all-profiles`](indexing.md#index-eval).

## Sections

| Section | Configures | Page |
|---|---|---|
| `[zotero]` | the library, the local and web API URLs, the API key variable | [MCP clients](mcp-clients.md) |
| `[storage]` | the cache directory | [above](#the-cache-directory) |
| `[mcp]` | how `laboro mcp` is served: stdio or Streamable HTTP, the loopback address and path; `max_response_chars`, the most characters one document, section or page read returns; `log_calls`, the call log | [MCP clients](mcp-clients.md#http), [Reading documents](mcp-clients.md#reading-documents), [Call log](mcp-clients.md#call-log) |
| `[mineru]` | the MinerU server, tier, OCR mode, how long it may parse a PDF (`parse_timeout`, per page; see [Convergence and failures](indexing.md#convergence-and-failures)), the tasks Laboro keeps in flight (`concurrency`; the server parses several at once only when started with its own `--concurrency`, see [Concurrency](indexing.md#concurrency)) | [Getting started](getting-started.md#the-mineru-tier) |
| `[chunking]` | dropped block types, bibliography handling, chunk sizes | [Chunking](chunking.md) |
| `[embeddings.NAME]` | embedding endpoints: URL, model, prefixes, request limit | [above](#embedding-endpoints-vectors-and-indexes) |
| `[vectors.NAME]` | dense or BM25 vectors of chunks, equations, figures, tables or items, and what text each embeds | [above](#embedding-endpoints-vectors-and-indexes), [Chunking](chunking.md#what-is-embedded) |
| `[indexes.NAME]` | Qdrant collections, their vectors and chunking overrides | [above](#embedding-endpoints-vectors-and-indexes) |
| `[models.NAME]` | chat models: URL, model, `vision`, `reasoning_effort`, `max_output_tokens`, request limit, timeout, prices of input, output, cached and cache-write tokens | [Enrichment](chunking.md#enrichment), [Costs](indexing.md#costs) |
| `[enrichment.TARGET]` | optional LLM annotations per target (`context`, `equations`, `figures`, `tables`): the model and the text window; off without any | [Enrichment](chunking.md#enrichment) |
| `[qdrant]` | the Qdrant gRPC URL, the REST URL `index status` reads collection sizes from (default: the gRPC host on port 6333) and the API key variable | [Indexing](indexing.md#index-status) |
| `[rerankers.NAME]` | rerank endpoints (`/rerank`, `api = "cohere"` or `"tei"`) and their default relevance threshold | [Search](search.md#rerank) |
| `[retrieval]`, `[retrieval.NAME]` | retrieval profiles and the default one; fusion weights and threshold overrides | [Search](search.md#retrieval-profiles) |
| `[translator]` | the Zotero translation server URL, lookup timeout and concurrency | [Adding and enriching items](items.md#the-translation-server) |
| `[usage]` | whether the usage log is written (costs are in US dollars) | [Indexing](indexing.md#costs) |
| `[tags]` | the exclusion tag, and whether and with which names items are tagged by index state | [Indexing](indexing.md#tags) |

`library_id = "0"` means the local library of the running Zotero. For web
access and web writes, set it to your numeric user ID (or a group ID with
`library_type = "groups"`), shown at
[zotero.org/settings/keys](https://www.zotero.org/settings/keys).

`[zotero].write_backend` says where writes go: `auto` (the default) writes
through the local API of a running Zotero 10 when it can write and through the
web API otherwise, `local` and `web` only through that one. `--write-backend` on
`laboro mcp` and `laboro item add|enrich` overrides it. See
[Where writes go](mcp-clients.md#where-writes-go).

## The annotated sample

This is the output of `laboro config init`, included from
[`src/config/sample.toml`](https://github.com/kunzaatko/laboro/blob/trunk/src/config/sample.toml),
whose keys the tests keep equal to the built-in defaults:

```toml title="config.toml"
--8<-- "src/config/sample.toml"
```
