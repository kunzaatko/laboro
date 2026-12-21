# Architecture

Laboro is a single Rust binary for one user, one machine and one Zotero
library. It has two commands:

- `mcp` serves Zotero read/write tools and `zotero_semantic_search` over stdio,
  or over Streamable HTTP on a loopback address (`[mcp]`, `--transport http`).
- `index extract | sync | rebuild` turns the library's PDFs and items into the
  Qdrant collections of the configured indexes for semantic search;
  `index eval` measures retrieval profiles, `index search` runs one query and
  `index status` reports each index's state and coverage, all read-only.

Both commands reuse the same capability modules; MCP handlers are thin adapters
and never call MCP tools internally.

## Data flow

```mermaid
flowchart LR
    zotero["Zotero<br/>(local API, web fallback)"]
    mineru["MinerU API server<br/>(external process)"]
    zipcache["result ZIP cache<br/>(#lt;cache_dir#gt;/mineru)"]
    chunk["parse + chunk<br/>(structured_content.json)"]
    enrich["[enrich]<br/>(optional chat,<br/>#lt;cache_dir#gt;/enrichment)"]
    embed["embed per vector<br/>(OpenAI-compatible,<br/>#lt;cache_dir#gt;/embeddings)"]
    qdrant[("Qdrant<br/>(points)")]
    client["MCP client"]
    search["zotero_semantic_search"]
    embedquery["[embed query]"]
    query["profile: prefetches, fusion,<br/>[documents], [rerank]"]
    hits["self-describing hits"]

    zotero -- "PDF attachments + parent item data" --> mineru
    mineru --> zipcache --> chunk --> enrich --> embed --> qdrant
    client --> search --> embedquery --> query --> hits
    qdrant --> query
```

1. **Zotero** lists the PDF attachments in scope (`--item`, `--collection`,
   `--all`) with their parent item's `data` JSON. Reads are local-first.
2. **MinerU** parses each PDF through its `/v1/tasks` HTTP API. The server's
   result ZIP is cached unchanged, keyed by attachment key, Zotero `md5`, tier
   and OCR mode.
3. **Chunking** parses `structured_content.json`, applies the element policy
   (drop list, footnotes, cross-page joins, text inside figures, front matter,
   heading depth from numbering),
   builds atomic units (equation groups, theorem-like statements, lists,
   tables as Markdown, figure captions, code), packs them inside one section,
   resolves in-text references to equations, figures and tables, and gives a
   figure or table mentioned in one chunk to that chunk.
4. **Enrichment** (optional, `[enrichment.TARGET]`) asks the OpenAI-compatible
   chat model each target names (`[models.NAME]`) for a situating note per
   chunk (`context`) and a description per equation run, figure (from its
   image, for a `vision` model) and table, cached on disk by target, model,
   prompt version and input.
5. **Vectors** (`[vectors.NAME]`) compose their own text per chunk (context
   lines, then the chunk's parts of the selected block types), per element
   (a run of display equations, a figure or a table of a chunk: its content
   and description, after context lines such as the text just before it) or
   per Zotero item (labelled fields); an image vector takes a figure's image
   from the result ZIP. A dense vector's text or image
   goes to its `[embeddings.NAME]` OpenAI-compatible `/embeddings` endpoint,
   through an on-disk cache keyed by endpoint identity and text; a BM25
   vector's text goes to Qdrant, which computes the sparse vector
   (`qdrant/bm25`, IDF modifier).
6. **Qdrant** holds one collection per `[indexes.NAME]`, with that index's
   named dense and sparse vectors. Chunk points (`index.level = "chunk"`),
   element points (`equation`, `figure`, `table`) and item-level document
   points (`index.level = "document"`) have deterministic UUIDv5 IDs; chunk
   and element points carry `index.chunk_id`, the ID of the chunk that holds
   them (their own, for a chunk). One
   sync fans out: each PDF is extracted once, chunked and enriched once per
   distinct chunking, and written to every index.
7. **Search** runs a retrieval profile (`[retrieval.NAME]`): one Query API
   request with a prefetch per vector (each restricted to its vector's level),
   RRF or DBSF fusion, optional grouping by item, an optional first query over
   document points that restricts the chunk prefetches to the best items, and
   an optional rerank through a `/rerank` endpoint (Cohere or TEI shape). A profile
   that prefetches element vectors takes every fused point, groups them by
   `index.chunk_id` in fused order (Laboro groups them: Qdrant's query groups
   re-fuse per group), fetches chunks missing from their group by ID in one
   request, and returns chunk hits listing the elements that `matched`; item
   grouping applies after it. The caller's filter (Qdrant's structure over the
   named fields of `semantic::filter`, checked before anything is searched)
   and the bibliography exclusion apply to every prefetch and to the fused
   query. Hits are built from the payload alone.

## Module map

| Module | Owns | Must not know about |
|---|---|---|
| `delivery::cli` | argument parsing, `--json` outputs, exit codes (0 success, 1 failure, 2 usage error), the generated reference in `docs/cli.md` | Zotero/MinerU/Qdrant internals |
| `delivery::output` | configuration header (indexes and endpoints as trees), planning spinner, stage bars, the overall row and the item lines with their fade, redrawn by a ticker thread, or plain lines; plan and result rows (change symbols, titles fitted to the width), log lines with level markers, `≈` for estimates; summary table; the `tracing` format and writer that suspends the display | the domain's control flow |
| `delivery::meter` | the live display's arithmetic, synchronous with the clock injected: stage counts, working time per unit measured from request start to answer (queue waits excluded), each stage's time left divided by the service's concurrency, the extraction timeline from measured upload, parse (the server's busy time) and download rates, the run's time left composed through the pipeline, the never-decreasing share, each item's stage states | rendering, the domain's control flow |
| `delivery::status` | `index status`: sections gathered independently (Qdrant, Zotero listing, coverage, index cost and estimate, caches), text and JSON | writes of any kind |
| `delivery::usage` | spend tables and lines grouped index › vector › endpoint and profile › endpoint, and `laboro usage` over the usage log | model requests |
| `delivery::mcp` | MCP tool surface (`tools`, `models`, `resources`), `summary` (item summaries, the collection tree), `reading` (attachment parts from the extraction cache, shared by `zotero_read_document` and the resources; the response limit and its continuation), `scope` (scoped item reads and the check of write operations) and `server`: one `LaboroServer` built at startup, served over stdio or Streamable HTTP (axum, every session a clone of it) | semantic internals beyond the `Searcher` and the outline |
| `zotero` | bounded Zotero capability: generated SDK, local-first reads and writes, the write-service selection (`driver::ZoteroDriver::write_service`), `indexing_service` (attachment listing for indexing), `local_write` (local API keys, the authorization prompt and the local write transport), `scope` (the collections `laboro mcp --scope` limits the server to: the expanded set, membership, searches and tag listings merged over its collections) | semantic internals, MCP presentation |
| `zotero::translation` | metadata translation: identifiers, conversion and merge (synchronous), the translation-server client and its answer cache, open-access PDFs, and the `lookup`/`enrich` operations shared by MCP and `laboro item` | MCP presentation, CLI output, the write backend choice |
| `config` | strict TOML grammar (`[zotero]`, `[storage]`, `[mcp]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[models.*]`, `[enrichment.*]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]`, `[translator]`, `[usage]`), source precedence, secret resolution; `config::profiles` resolves and cross-checks the named tables | secret values in diagnostics |
| `semantic::mineru::client` | the MinerU `/v1/tasks` client generated from `openapi/mineru-api.json`, a hand-written fallback for upload and result URLs on other origins, origin-scoped bearer auth, poll back-off, the phase events, health check | caching, chunking |
| `semantic::mineru::document` | hand-written, unknown-tolerant serde types for `structured_content.json` | MinerU transport |
| `semantic::mineru::outline` | the section tree and page spans of an extraction as slices of MinerU's `markdown.md`, nested like chunk heading paths | I/O, Zotero |
| `semantic::mineru::chunker` | `ChunkingConfig`, packing units into chunks, the elements (equations, figures, tables) each chunk holds, `CHUNKER_VERSION`; `units` (element policy, unit building), `table` (HTML to Markdown), `references` (cross-reference labels) | Zotero metadata, Qdrant, I/O |
| `semantic::enrich` | optional enrichment per target through named chat models: prompts per element kind and their versions, figure images as data URLs, the disk cache, a request limit per model | chunking, Qdrant |
| `semantic::eval` | `index eval`: query file (graded passages, elements, splits), hit matching, recall@k, MRR, graded nDCG@10, the element share and latency per profile, the side-by-side table | writes of any kind |
| `semantic::cache` | result-ZIP cache: key, validation, atomic publication | MinerU transport |
| `semantic::payload` | Zotero parent/attachment projection through a constant field allowlist | chunking |
| `semantic::index` | pure functions: chunk and document fingerprints, `parent_hash`, UUIDv5 point IDs, chunk, element and document payload composition, `PAYLOAD_VERSION` | I/O |
| `semantic::profiles` | the resolved profile types (endpoints, vectors and their text composition, indexes, rerankers, retrieval profiles) and vector definitions for fingerprints | I/O |
| `semantic::embedding` | OpenAI-compatible embeddings client: batching, configured dimensions, bounded retry, one request limit per endpoint | Qdrant |
| `semantic::embedding_cache` | on-disk vectors keyed by endpoint identity and composed texts | endpoints, Qdrant |
| `semantic::rerank` | `/rerank` client (`cohere` and `tei` response shapes) with bounded retry and a per-endpoint request limit | Qdrant |
| `semantic::qdrant` | the only `qdrant-client` user: collection schema (named dense and BM25 vectors) and mismatch detection, the one `PAYLOAD_INDEXES` list, state scroll, upsert, delete/set-payload by filter, profile queries (prefetch, fusion, groups), retrieval by ID, facet counts, the server version and collection sizes from the REST telemetry | embedding, Zotero |
| `semantic::extract` | resolves selectors to targets (concurrent lookups), weighs them and runs extraction into the cache | embedding, Qdrant |
| `semantic::pipeline` | the two lanes: extraction ahead (`[mineru].concurrency`), processing (`DOCUMENTS_IN_FLIGHT`); `PLANNING_CONCURRENCY` | services, Zotero, Qdrant |
| `semantic::pages` | page counts of local PDFs (`lopdf` metadata) and MinerU results, size-based estimates | everything else |
| `semantic::sync` | per-index classification, deletion planning, rebuild planning (in place or recreated, the removal guard), coverage counts, document points, the fan-out sync/dry-run/rebuild work run through the pipeline | transport details |
| `semantic::progress` | the display-only `Progress` hook (planning steps, target weights and the stages each target runs, stages, the phases at MinerU, lane units queued, sent, done or reused from a cache, target outcomes), plan and result `Row`s with their `Change`, log lines with their `Level`, and `NoProgress` | rendering |
| `semantic::filter` | the filter-field table (name, type, payload paths, levels), validation of a caller's filter with positional errors, its conversion to Qdrant conditions, and the filter's JSON Schema | I/O |
| `semantic::search` | the `Searcher`: profile compilation, the documents stage, grouping by chunk and the parent fetch, rerank, the bibliography exclusion, facets of a filter field, hit mapping | MCP presentation |
| `semantic::lock` | advisory file lock for writing index commands | everything else |
| `semantic::usage` | reported usage parsing, tallies and ledgers, batch attribution (largest remainder), `index.usage`, prices and report-time costs, recorded usage for status | I/O |
| `semantic::usage_log` | the append-only `<cache_dir>/usage.jsonl`: line format, locked appends that only warn on failure, reading | index state |

`src/lib.rs` owns the module tree and a narrow `test_support` facade for the
`laboro-tests` workspace member. Internal modules are private or
`pub(crate)`.

## Layering

```mermaid
flowchart TD
    adapters["CLI / MCP handlers<br/>(thin adapters, anyhow errors)"]
    capabilities["semantic and Zotero capability modules<br/>(concrete types, thiserror errors)"]
    external["external boundaries: Zotero APIs, MinerU server, embedding endpoint, Qdrant"]

    adapters --> capabilities --> external
```

## Invariants

1. **Qdrant is the only index state.** Every point carries `index.level`,
   `index.fingerprint` and `index.parent_hash`; what is indexed is read back by
   scrolling each index's collection. There is no database, ledger, job table
   or cursor; the embedding cache is a cache, never consulted for state.
2. **Sync converges idempotently.** Per attachment and index, the content
   fingerprint (SHA-256 over attachment key, `md5`, `mtime`, MinerU tier and
   OCR mode, chunker version, the index's effective chunking, payload version,
   each enabled enrichment target's model, window and prompt version, and the
   definitions of the index's chunk- and element-level vectors with their
   endpoints' identity and document prefix) decides the action. Point IDs are
   UUIDv5 over `library:chunk:attachment:fingerprint:ordinal` (element points:
   `library:element:…:ordinal`, document points:
   `library:document:item:fingerprint`), so a rerun after any interruption
   rewrites the same IDs and then deletes stale points. Parent-item metadata is
   not in the chunk fingerprint; `index.parent_hash` drives metadata-only
   updates without re-embedding. Document fingerprints cover the item's parent
   hash and the document-level vectors.
3. **Only unscoped sync deletes**, and only against a complete, non-empty
   listing. Large deletions (over half of the indexed attachments and more than
   10) need `--force`. A failed attachment listing skips deletion. `rebuild`
   replaces the points of its selection; it recreates a collection only when
   its layout differs, and removing what is outside the selection then needs
   `--force` (with `--all`, only past the same guard).
4. **One advisory lock** (`<cache_dir>/index.lock`, `File::try_lock`) serialises
   writing index commands (non-dry-run `extract`, `sync` and `rebuild`). Dry runs
   and the MCP server take no lock.
5. **MinerU is an external server.** Laboro is an HTTP client of a
   separately operated MinerU 4.x API server and never starts or supervises it.
6. **Secrets are never logged.** Configuration holds environment variable names
   (`api_key_env`); values are resolved only where a client is built, are never
   printed, and the MinerU key is sent only to the configured server's origin.
7. **Providers own payload roots.** The `zotero` roots come from
   `semantic::payload`; the `chunk` and `element` roots come from the chunker;
   the `index` root comes from `semantic::index`; the `links` root (Zotero
   desktop links) comes from `semantic::links`. There is no global chunk model. MCP resources
   use the `laboro://` scheme; `zotero://` is only for links that open Zotero.
8. **Zotero reads and writes are local-first**. Reads fall back to the
   authenticated web API. Every write (the write tools, the translation
   operations) goes through Zotero 10's local API when it is reachable, can
   write and is authorised, and through the web API otherwise; the backend is
   chosen once per operation before its first write (`[zotero].write_backend`,
   `--write-backend` on `laboro mcp` for the session and on writing commands,
   never by an MCP tool parameter). An operation never switches backends, a
   failed write is never retried through the other one, and a denied
   authorisation is an error naming the web override, not a fallback. Versions
   are per backend: results and conflicts carry the writing backend's version
   and `context.source`.
9. **Semantic search and Zotero-native search stay separate tools**
   (`zotero_semantic_search` versus `zotero_search_items`).
10. **Dry runs and `index status` are read-only**: Zotero, the cache directory
    and the collection only; no MinerU, embedding endpoint, Qdrant writes or
    lock. Status classifies with the same planner as the dry run.
11. **Progress is display-only.** `status`, `extract`, `sync` and `eval`
    report planning steps, targets, stages and lane units through
    `&dyn Progress`; nothing the hook does feeds back into the run, and
    `NoProgress` is a complete implementation.
12. **Concurrency keeps per-attachment guarantees.** Extraction runs ahead of
    the other stages; an attachment's points are upserted only once all of
    them are embedded, a failure fails only its attachment, and deletions of
    absent attachments run after every target has finished.
13. **Usage is recorded, priced at report time.** Clients return the usage
    providers report; points keep theirs in `index.usage` and caches keep that
    of their entries. The usage log (`<cache_dir>/usage.jsonl`) is an
    append-only record, never index state: nothing reads it but `laboro usage`,
    a failed write only warns, and it holds no query or document text, URLs or
    keys. Prices are never fingerprint inputs.
14. **The MCP HTTP server is loopback-only.** It has no authentication, so a
    non-loopback bind is a configuration error, and rmcp refuses requests
    whose `Host` or `Origin` is not local (DNS rebinding). Remote access waits
    for authentication.

## Error handling

- `anyhow` at the binary boundary: CLI handlers and MCP tool handlers.
- `thiserror` for capability modules where callers match variants.
- No `unwrap()`/`expect()` in non-test code.

## Async and blocking

- Async lives at external I/O boundaries: MinerU, Zotero, the embedding
  endpoint, Qdrant and the MCP transport.
- Chunking, fingerprints, payload composition and the cache stay synchronous;
  blocking file work called from async code runs on `spawn_blocking`.

## Workspace structure

```
laboro (root crate)
├── src/
│   ├── main.rs, lib.rs    # thin binary entry point; module tree + test_support
│   ├── delivery/          # cli.rs, output.rs, status.rs, usage.rs and mcp/ (tools, models, server)
│   ├── zotero/            # bounded Zotero capability
│   ├── semantic/          # extraction, chunking, cache, payload, vectors, search
│   ├── config/            # strict TOML grammar and resolution
│   └── text.rs            # safe text rendering for progress output
├── tests/                 # laboro-tests member (live Zotero integration tests)
├── openapi/               # Zotero web API and MinerU API OpenAPI documents (Progenitor input)
├── build_support/         # build-time client and httpmock helper generation
├── deploy/mineru/         # MinerU image for the local services pod (Podman)
├── openspec/              # change proposals, designs, specs, tasks
└── build.rs               # build-support coordinator
```

The Zotero SDK is generated at build time from `openapi/zotero-web-api.json`
alone; builds never touch the network. Fields the MCP read tools need are
declared in that document. The MinerU client is generated from
`openapi/mineru-api.json`, the server's `/openapi.json` converted to OpenAPI
3.0 by `build_support/mineru_openapi.py`; `just mineru-openapi` refreshes it
from a running server.

## Build, test, release

- Build `just build`; format `just format`; lint
  `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`.
- Test tiers are nextest profiles in `.config/nextest.toml`:
  - `ci` covers unit and snapshot tests, and is what CI runs.
  - `default` (`just test`) adds the read integration tests, which need a live Zotero, and the write integration tests through its local API (skipped without a key stored by `laboro zotero authorize`).
  - `gate` (`just test-gate`) adds the web write subset against the Zotero web API. It is for final gates only, because frequent calls get 403s or 429s.
- `just test-unit` runs the main crate only.
- The Qdrant store has ignored live tests (`live_store_roundtrip`,
  `live_bm25_vectors`, which pins the server-side BM25 request shape and
  weighted RRF). Both need `QDRANT_URL` and use a temporary collection. `live_rerank` needs
  `RERANK_URL` and `RERANK_MODEL` (for example `llama-server --reranking`).
- Developer services: `just services-up` runs Qdrant and MinerU in one Podman
  pod; `just mineru-serve` runs MinerU natively (for the Apple GPU).
- Release `just release <patch|minor|major>` (cargo-release, cargo-dist, signed
  tags, git-cliff).
- Edition 2024, stable Rust; `Cargo.toml` `rust-version` is the declared
  minimum.

## How to change X

### Add a payload field from Zotero

1. Add the native field name to `PARENT_FIELDS` in `semantic::payload` (or a
   derived field in `parent_item_payload`).
2. If it is filterable, add one entry to `PAYLOAD_INDEXES` in `semantic::qdrant`
   and a filter in `semantic::search`.
3. Update snapshots. Parent-only changes are applied by `update-metadata`
   without re-embedding; changes to chunk or index roots need a
   `PAYLOAD_VERSION` bump.

### Change chunking

1. Edit `semantic::mineru::chunker` (or `units`, `table`, `references`) and
   bump `CHUNKER_VERSION`.
2. The fingerprint changes, so the next `index sync` re-embeds from the cached
   MinerU results.
3. Measure before and after with `laboro index eval --all-profiles`: two
   indexes with different `chunking` overrides, and a profile on each.

### Change the payload layout

Bump `PAYLOAD_VERSION` in `semantic::index`; update the payload snapshot and
`openspec/` specs.

### Add or change a search filter

1. Add the field to `FIELDS` in `semantic::filter` (name, type, payload paths,
   levels, where its values come from).
2. Declare a payload index of the field's type in `PAYLOAD_INDEXES` for each
   path (a test checks it); existing collections gain it at the next sync.
3. Update the tool-surface and filtering-document snapshots.

### Add a new MCP tool

1. Define request/response as concrete structs.
2. Put the logic in the owning capability module, not in the handler.
3. Add a thin handler; keep `index` able to reuse the same service.

### Change embedding or MinerU settings

Edit `config::grammar`, its validation in `config/mod.rs` (or
`config/profiles.rs` for the named tables), and the fingerprint inputs in
`semantic::index` or the vector definition in `semantic::profiles` if the
setting changes what is indexed.

### Add a retrieval feature

Add the key to `ProfileRaw` (`config::grammar`), validate it in
`config::profiles`, compile it in `semantic::search`, and describe it in
`semantic::docs::retrieval_profiles_markdown`, which serves
`laboro://docs/semantic/retrieval-profiles`.

### Change Zotero routing

Reads prefer the local API and use the web API only after the local path fails.
Writes select their backend once, before the first write, in
`ZoteroDriver::write_service` (`SelectedWriteService`); write tools and the
translation operations (`zotero::translation::writer`) only use the selected
service and never route requests themselves. The local write transport and its
keys live in `zotero::local_write`; server-directed pauses (`Backoff`,
`Retry-After`) and create retries live in the gateway (`zotero::client`).
Record the decision in the relevant OpenSpec change.

## V1 MCP tool catalog

Eleven tools over the configured Zotero library.

### Read tools (local API, web fallback)
- `zotero_search_items` — search items with filters, sort, offset paging
- `zotero_get_items` — many items by key with optional expansions
- `zotero_list_collections` (the whole tree), `zotero_list_tags`
- `zotero_read_document` — one part of a PDF attachment: outline, section,
  pages, document, Zotero full text, metadata; the same text as the attachment
  resources, capped by `[mcp].max_response_chars` with an offset continuation

### Semantic search (Qdrant)
- `zotero_semantic_search` — passages or papers retrieved by a configured
  retrieval profile (`profile`, an enum of the configured names, default
  `[retrieval].default`); optional filters `item_keys`, `item_types`, `tags`,
  `collection_key`, `creator`, `year_from`, `year_to`, `include_bibliography`.
  Hits carry score, level, item key, title, creators, year, item type, and for
  chunks the attachment key, heading path, pages, text, resolved
  `references` (equations, figures, tables cited in the chunk) and the URI of
  the section holding them and, in profiles with element vectors, the
  equations, figures and tables that `matched` (with a figure's or table's
  image URI), for documents the abstract and the
  PDF attachments with their outline URIs.

### Write tools (local API first, web fallback)
- `zotero_write_items`, `zotero_write_collections`, `zotero_write_attachments`

### Metadata translation (translation server; writes local-first)
- `zotero_lookup_identifier` — look up DOIs, ISBNs, PMIDs, arXiv IDs; `add: true`
  creates the missing items with an open-access PDF
- `zotero_enrich_items` — fill empty fields of library items from their
  identifier; `apply: true` writes and attaches missing PDFs

### Conventions
- Library identity comes from configuration; every result carries it in
  `context`.
- Results use a structured envelope: `summary`, `context`, result data, `page`,
  `warnings`, `partial_failures`.
- `zotero_search_items` and `zotero_list_tags` page by `offset` and `limit`
  (at most 100) and return `total` and `next_offset`.
- Items are returned as summaries (citing fields, PDF attachments, Zotero
  link); `include` adds full records.
- Write tools take arrays of discriminated operations (`op`); mixing `set` with
  incremental `add`/`remove` is rejected.
- Mutations require `expected_version` (`If-Unmodified-Since-Version`); conflicts
  return structured responses.

## Dependencies

Each dependency must be justified in its commit. Core crates:

- `clap`, `rmcp`, `tokio`, `tokio-util`, `serde`/`serde_json`/`toml`
- `anyhow` (binary boundary), `thiserror` (capabilities)
- `reqwest` (Zotero web API, MinerU, embeddings), `progenitor-client` plus
  build-time `progenitor` (Zotero SDK)
- `qdrant-client` (pinned, gRPC), `sha2`/`uuid`/`hex` (fingerprints, point IDs)
- `zip` (result-ZIP validation and reading), `secrecy`, `directories`,
  `tempfile`
- Dev: `httpmock`, `insta`
