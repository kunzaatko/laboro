## Why

`zotero_semantic_search` ranks chunks only by dense similarity from a small embedding model. The science-aware-chunking eval shows where that fails:
- notation queries, which name symbols such as `g_ij`, `k_sub` or `\hat{a}_{ik}`;
- equation groups written mostly in LaTeX;
- exact terms that the model blurs.

These are keyword problems. Qdrant 1.20 scores a full-text payload index with BM25 and fuses it with a dense query in one request. This needs no extra model, no sparse embedding and no re-indexing of points (`ZoteroMCP-jel.2`).

## What Changes

- **BM25 keyword index.** `chunk.text` gets a full-text payload index with BM25 scoring.
  - Its language (stemming and stopwords) and a list of extra stopwords are configurable. The default extra stopwords are LaTeX markup commands such as `mathbf` and `boldsymbol`.
  - `ensure_collection` creates the index when it is missing, and re-declares it when its parameters differ. This also covers an index created before the server supported scoring. Existing collections therefore gain the keyword index on the next sync without re-indexing.
- **Search modes.** A new `[search]` namespace selects `mode`:
  - `dense`, today's behaviour;
  - `keyword`, BM25 only;
  - `hybrid`, dense and BM25 candidates fused by reciprocal rank fusion or distribution-based score fusion.
  It also sets `fusion`, `rrf_k`, `candidates`, `keyword_language` and `keyword_stopwords`. The default mode is decided by `index eval`.
- **Per-query mode.** `zotero_semantic_search` takes an optional `mode` that overrides the configured one, and `index eval` takes `--mode`. A hit's `score` is documented per mode.
- **Server version check.** Keyword and hybrid search need Qdrant 1.20 or newer. On an older server they fail with an error that names the server version and suggests `mode = "dense"`. Dense search keeps working on any supported server.
- **Documentation.** The point-schema documentation resource, the README and ARCHITECTURE describe the keyword index and the modes.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `semantic-search`: search modes, fusion, per-query `mode`, the meaning of `score`, and the server version check.
- `semantic-index-configuration`: the `[search]` namespace.
- `semantic-point-payload`: the BM25 full-text index on `chunk.text`.
- `semantic-index-sync`: `ensure_collection` reconciles index parameters, and `index eval --mode`.

## Impact

- **Code:**
  - `src/semantic/qdrant.rs`: index parameters and reconciliation, fused and keyword queries, server version.
  - `src/semantic/search.rs`;
  - `src/config/`;
  - `src/delivery/mcp/tools.rs`: the `mode` input;
  - `src/delivery/cli.rs`: `eval --mode`;
  - `src/semantic/eval.rs`;
  - `src/semantic/docs.rs`.
- **No re-indexing.** Points, payloads and fingerprints do not change, so `PAYLOAD_VERSION` and `CHUNKER_VERSION` stay. The next `index sync` adds the index.
- **Runtime.** Qdrant 1.20 or newer for keyword and hybrid search. The `justfile` pin moves to 1.20.3 with the dependency update.
- **Dependencies.** No new crates; `qdrant-client` 1.20 already has text queries, BM25 index parameters and RRF.
