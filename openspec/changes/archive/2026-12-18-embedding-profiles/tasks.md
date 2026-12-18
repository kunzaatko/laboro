## 1. Configuration

- [x] 1.1 Grammar: `[embeddings.*]`, `[vectors.*]`, `[indexes.*]` (with chunking overrides), `[qdrant]` without `collection`; validation errors name keys; `config init` prints a working layout (one endpoint, `body` + `keywords` vectors, one index).
- [x] 1.2 Remove `[embedding]`, `embed_parts`, `[search].keyword_*`.

## 2. Composition

- [x] 2.1 Chunks keep per-unit block types and text; snapshot shows identical `chunk.text`.
- [x] 2.2 Per-vector embedded text (`context`, `blocks`) and document text (`fields`); unit tests per scenario.
- [x] 2.3 Verify Qdrant 1.20.3 server-side BM25 inference options (language, stopwords) and pin the request shape in a live test.

## 3. Qdrant and sync

- [x] 3.1 Collections with named dense and sparse vectors per index; vector mismatch detection.
- [x] 3.2 Document points (scope, IDs, parent-hash updates, deletion guards).
- [x] 3.3 Fan-out: one extraction, chunking and enrichment per distinct chunking, writes per index; `--index`.
- [x] 3.4 Embedding cache (read before, write after, per attachment file); status shows its size.
- [x] 3.5 `index status` per index.

## 4. Verification

- [x] 4.1 Test library: two indexes from one MinerU pass; rebuild sends no embedding request (count via mock or log).
- [x] 4.2 Docs: configuration and indexing pages rewritten for profiles.
- [x] 4.3 `just format`, clippy, `just test`, `openspec validate --strict`.
