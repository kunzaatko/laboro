## Context

ZoteroMCP is a single Rust binary: an MCP server over one Zotero library plus an `index` CLI that turns the library's PDFs into a Qdrant collection for semantic search. One user runs it on one machine against one library. The previous design optimised for concurrent writers, lost confirmations and schema drift that this deployment does not have, and the implementation of that design is mostly unreachable. MinerU 4.x additionally removed the one-shot CLI the provider used.

Goals: a usable end-to-end product (index a library, search it from an MCP client) with code that is small enough to reason about in one sitting.

Non-goals: multiple collections per configuration, multiple embedding backends, local in-process embedding models, sparse/hybrid retrieval (follow-up), non-PDF attachments (follow-up), exactly-once delivery, concurrent writers.

## Decisions

### D1. Qdrant is the only index state

Every point carries `index.fingerprint` and the Zotero keys/versions it was built from. The set of indexed attachments and their fingerprints is read back by scrolling the collection with a payload selector and no vectors. There is no SQLite ledger, job table, membership table or cursor table.

*Why:* the ledger duplicated what Qdrant already stores and created a second source of truth that then needed generations, CAS and recovery to keep consistent. A scroll over tens of thousands of small payloads takes seconds.

*Alternative rejected:* the one-table ledger proposed in the review. It is simple but still a second copy of state that can diverge from the collection, and it keeps the SQLx/migration toolchain alive for one table.

### D2. Convergence through idempotent writes

For each attachment, the sync loop computes a fingerprint. If it differs from the fingerprint on the attachment's points, the loop:

1. upserts the new points with `wait=true`;
2. deletes the attachment's points whose fingerprint differs.

Point IDs are UUIDv5 over `(library, attachment key, fingerprint, ordinal)`, so a rerun after any crash rewrites the same IDs and then deletes leftovers. The worst intermediate state is that both the old and new points of one attachment are visible briefly; for search this is harmless.

### D3. Fingerprint, not identity zoo

The fingerprint is SHA-256 over canonical JSON of:

- the attachment key;
- the Zotero attachment `md5` and `mtime`;
- the MinerU request options (tier, OCR mode);
- the chunker version;
- the payload version;
- the embedding `base_url`, `model`, `dimensions` and `document_prefix`.

The fingerprint excludes parent-item metadata. Every point stores `index.parent_hash`, the SHA-256 of the canonical JSON of the projected parent payload; it is compared instead of the Zotero version, which is `0` for local libraries. When the hash differs but the fingerprint is unchanged, the loop overwrites `zotero.parent_item` and `index.parent_hash` by filter (`set_payload`), with no re-embedding.

The extraction cache key is SHA-256 over the attachment key, `md5`, and the MinerU request options. Any configuration change that should re-index (for example a new embedding model) therefore makes every fingerprint stale automatically. That replaces collection-schema generations and "stale vector" bookkeeping.

### D4. `ensure_collection` and `index rebuild`

On every writing run, `ensure_collection`:

- creates the collection if it is absent, with one named dense vector `dense` (cosine);
- verifies that the existing `dense` vector size equals the embedding dimension;
- creates the declared payload indexes, which is idempotent.

A size mismatch is an error that tells the user to run `index rebuild`. `index rebuild` deletes and recreates the collection and then runs an unscoped sync. There are no repair intents, binding fences or claim states.

### D5. Deletion by complete listing

Only an unscoped sync (`index sync --all`) removes points. It deletes attachments that are present in the collection but absent from a complete, successful listing of the library's PDF attachments. Two guards protect against a bad listing:

- An empty listing removes nothing.
- A deletion set larger than half of the indexed attachments (and more than 10 attachments) is refused unless `--force` is given.

This replaces `/deleted?since=` cursors, stable-version retries, local and Web cursor partitions, and the removal-evidence taxonomy. A selector-scoped sync never deletes points of attachments outside its scope.

### D6. One process lock

Writing commands (`extract`, `sync` without `--dry-run`, `rebuild`) hold an advisory `File::try_lock` on `<cache_dir>/index.lock` for their duration. A second writer fails fast with a clear message. Dry runs and the MCP server take no lock. Cache entries are published by writing a temp file in the same directory, syncing it, and renaming it into place. There are no per-key locks or entry lifecycle states.

### D7. MinerU as a separately operated service

The user runs a MinerU 4.x API server. The recommended invocation is a `just mineru-serve` recipe that runs `uvx --python 3.12 --from "mineru==<pinned>" mineru-api --host 127.0.0.1 --port 8000 --tier <tier>`. ZoteroMCP is a client of the documented `/v1/tasks` API and handles one PDF per task:

1. `POST /v1/tasks` with JSON `{"files":[{"file_name","bytes","sha256sum"}],"tier"?,"ocr_mode"?,"output_formats":["default"]}` returns 202.
2. `PUT` the raw PDF bytes to `files[0].upload.url` with the returned `upload.headers`.
3. Poll `GET /v1/tasks/{task_id}` until the file reaches the `completed`, `failed` or `canceled` status. Per-file `error` objects are authoritative even on HTTP 200.
4. `GET files[0].result_url` returns the result ZIP. Relative URLs resolve against the configured base URL.
5. When the client times out, it sends `POST /v1/tasks/{id}/cancel` as a best effort.

`GET /v1/health` is used by `doctor`-style errors: an unreachable server produces one clear error before any work starts. The optional bearer key comes from an environment variable and is never sent to a host other than the configured server's origin.

*Alternative rejected:* `mineru-kit file-parse-server`, a synchronous multipart wrapper. It is an extra process to run, and it caps waits at one hour.

*Alternative rejected:* keeping the uvx CLI with `mineru-kit parse`. Its warm-up costs every invocation; a long-running server amortises model loading across a whole library and can run on another machine with a GPU.

### D8. Parse `structured_content.json`

The result ZIP contains:

- `markdown.md`
- `middle_json.json` (versioned `docvortex.middle` 2.0, strict, span-level)
- `structured_content.json` (consumer-facing; `pages[].blocks[]` with `type`, string `content`, optional `level`, `bbox` normalised to [0,1], `captions[]`, `footnotes[]`)

The provider parses `structured_content.json` into a few hand-written serde types with unknown fields ignored. Block content is already Markdown-inline text, which is exactly what is embedded. `metadata.producer.name` must be `mineru`; `metadata.producer.version` is recorded in the chunk payload.

Unknown block types are treated as plain text. `header`, `footer`, `page_number` and `aside_text` blocks are skipped.

*Why not middle JSON:* it is the stricter contract, but it needs span-tree flattening and about 29 block shapes. If `structured_content.json` drifts, switching is a local change behind the parser function. This replaces the quicktype/jq/json-patch/Typify pipeline, which was built for a format that no longer exists.

### D9. Chunking

A single structure-aware chunker works over the blocks in reading order:

- It maintains a heading stack from `doc_title` and `paragraph_title` levels.
- It starts a new chunk at every heading.
- It packs consecutive blocks up to a soft limit of about 1,800 characters and a hard limit of about 3,000 characters. Oversized blocks are split on sentence, then whitespace, boundaries.
- It keeps a table, equation or code block whole when it fits the hard limit.
- It attaches captions and footnotes to their block.

Chunks of a bibliography (a `ref_text` block, or a nearest heading such as References or Bibliography) are marked `chunk.bibliography`, because reference lists otherwise rank first for conceptual queries.

Each chunk records its text, heading path, 1-based page numbers, block types, and per-page bounding boxes.

The embedded text is contextualised: `"{item title}\n{heading path joined by ' > '}\n\n{text}"`. The stored `chunk.text` is the raw chunk text. The chunker version constant is part of the fingerprint.

### D10. Embeddings through one OpenAI-compatible endpoint

The client is a `reqwest` call to `POST {base_url}/embeddings` with `{"model","input":[…],"dimensions"?}`, batched by count, with a bearer key from an optional environment variable. This covers Ollama, LM Studio, vLLM, llama.cpp server, OpenAI, and other OpenAI-compatible gateways.

When `dimensions` is not configured, the dimension is probed once per run by embedding a short string. Retries are limited to a small fixed backoff on 429 and 5xx responses. There is no tokenizer accounting; over-long inputs surface the server error for that attachment. The default configuration targets a local Ollama.

*Why not FastEmbed/ONNX:* it is a large native dependency, and users who want local models already run Ollama.

### D11. Search tool with curated filters

`zotero_semantic_search` embeds the query and runs a Qdrant query on `dense`. Optional flat filters map to Qdrant conditions on indexed payload fields:

- `item_keys`
- `item_types`
- `tags` (any)
- `collection_key`
- `creator` (full-text match on flattened creator names)
- `year_from` and `year_to`
- `include_bibliography` (default false): chunks marked `chunk.bibliography` are otherwise excluded with a `must_not` condition

Each result carries:

- the score;
- the item key, title, creators and year;
- the attachment key;
- the heading path;
- the page numbers;
- the chunk text.

There is no raw filter grammar.

### D12. Zotero field allowlist instead of generated projections

Indexing reads item JSON `data` as `serde_json::Value` and keeps a constant allowlist of native field names. It derives:

- `year` from `date`;
- `creators` as display strings;
- `tags` as strings;
- `collections` as keys.

The Zotero SDK is generated by Progenitor from `openapi/zotero-web-api.json` alone. If MCP read tools need fields the catalog overlay used to add, those fields are added once to the checked-in OpenAPI document.

## Risks / Trade-offs

- **`structured_content.json` carries no schema version.** Mitigation: tolerant parsing, the producer version is recorded, the parser is isolated, and the parser is covered by a fixture captured from a real server.
- **A Qdrant scroll per sync grows with collection size.** Mitigation: a payload selector limited to three fields, and a page size of 1,000. Revisit at about 500k points.
- **Without an embedding cache, a configuration change re-embeds the library.** Accepted: changes are rare and local embedding is cheap relative to MinerU parsing, which stays cached.
- **Failed attachments are retried on every sync.** Accepted for the MVP; failures are reported per attachment and do not stop the run.
- **MinerU task records are in-memory on the server.** A server restart during polling yields `task_not_found`; the attachment fails and is retried on the next run.

## Migration Plan

1. Delete the old state database file (`state.sqlite` under the state directory) by hand. It is no longer read.
2. Start MinerU with `just mineru-serve` and Qdrant with `just qdrant-start`.
3. Run `zotero-mcp index sync --all`.

Old cache ZIPs are ignored because the cache key derivation changed.

## Open Questions

- Sparse/hybrid retrieval (Qdrant BM25 or SPLADE) is deferred until users report keyword-recall problems.
- `zotero-fulltext` as an explicitly selected alternative provider for HTML snapshots, EPUBs and users without MinerU is deferred.
