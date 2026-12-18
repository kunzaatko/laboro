## Why

Once the whole library is parsed by MinerU, the expensive part is done and cached. What remains open is how to embed it, and that depends on the library: which model, what text goes into a vector (body only, with headings, with LLM context, equations, captions), whether a paper-level vector over title, abstract and tags helps, and whether BM25 should see the same text. Today one configuration file holds one model, one composition and one collection, so every comparison needs a separate configuration and a full sync.

Qdrant cannot add a named vector to an existing collection (checked on 1.20.3: `PATCH` with a new dense or sparse vector fails with "Not existing vector name"). So a set of vectors is fixed per collection, and experiments need cheap new collections.

## What Changes

- **BREAKING: named embedding endpoints.** `[embeddings.NAME]` replaces `[embedding]`. One table per model and endpoint, with an `api` adapter key; this change ships `openai`, any OpenAI-compatible endpoint.
- **Named vectors.** `[vectors.NAME]` defines what one named vector holds:
  - `type`: `dense` (an embedding endpoint) or `bm25` (Qdrant's server-side BM25 into a sparse vector with IDF).
  - `level`: `chunk` or `document`.
  - For chunks, `blocks` (the MinerU block types whose content is embedded, same names as `[chunking].drop`) and `context` (lines put before it: `title`, `headings`, `enrichment`, `references`, `abstract`).
  - For documents, `fields` (Zotero fields such as `title`, `abstractNote`, `tags`, `creators`).
- **Named indexes.** `[indexes.NAME]` is one Qdrant collection with a list of vectors and optional chunking overrides. `[qdrant]` keeps only the server settings.
- **Document points.** Indexes with document-level vectors get one point per parent item, built from its metadata, next to the chunk points. Every point records its level in `index.level`.
- **BREAKING: BM25 becomes a vector.** The `chunk.text` full-text index and `[search].keyword_*` are replaced by `bm25` vectors, so what BM25 sees is configured like any other vector.
- **Sync maintains every index.** One extraction, chunking and enrichment pass per attachment feeds every configured index. Each index has its own fingerprint. `--index NAME` restricts `sync`, `rebuild` and `status`.
- **Embedding cache.** Vectors are cached on disk per vector definition and content, next to the MinerU cache. A rebuild, or a new index that reuses a vector definition, makes no embedding calls: important for paid or rented endpoints.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: `[embeddings.*]`, `[vectors.*]` and `[indexes.*]` replace `[embedding]` and the collection key of `[qdrant]`.
- `semantic-point-payload`: per-vector text composition, point levels, document points, BM25 as a sparse vector.
- `semantic-index-sync`: multiple indexes, per-index fingerprints, the embedding cache.

## Impact

- `src/config/` (grammar, `config init`), `src/semantic/embedding.rs` (endpoints, adapters, cache), `src/semantic/index.rs` (composition, fingerprints, point IDs), `src/semantic/qdrant.rs` (named dense and sparse vectors per index), `src/semantic/sync.rs` (fan-out to indexes), `src/semantic/mineru/chunker.rs` (chunks keep their units' block types and text, so a vector can select them).
- Existing collections must be rebuilt. MinerU results are reused; enrichment is reused when chunking is unchanged.
- Depends on nothing; `retrieval-profiles` builds on it, and the two are implemented on one branch.
