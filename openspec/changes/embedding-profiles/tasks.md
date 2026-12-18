## 1. Configuration

- [ ] 1.1 Grammar: `[embeddings.*]`, `[vectors.*]`, `[indexes.*]` (with chunking overrides), `[qdrant]` without `collection`; validation errors name keys; `config init` prints a working layout (one endpoint, `body` + `keywords` vectors, one index).
- [ ] 1.2 Remove `[embedding]`, `embed_parts`, `[search].keyword_*`.

## 2. Composition

- [ ] 2.1 Chunks keep per-unit block types and text; snapshot shows identical `chunk.text`.
- [ ] 2.2 Per-vector embedded text (`context`, `blocks`) and document text (`fields`); unit tests per scenario.
- [ ] 2.3 Verify Qdrant 1.20.3 server-side BM25 inference options (language, stopwords) and pin the request shape in a live test.

## 3. Qdrant and sync

- [ ] 3.1 Collections with named dense and sparse vectors per index; vector mismatch detection.
- [ ] 3.2 Document points (scope, IDs, parent-hash updates, deletion guards).
- [ ] 3.3 Fan-out: one extraction, chunking and enrichment per distinct chunking, writes per index; `--index`.
- [ ] 3.4 Embedding cache (read before, write after, per attachment file); status shows its size.
- [ ] 3.5 `index status` per index.

## 4. Verification

- [ ] 4.1 Test library: two indexes from one MinerU pass; rebuild sends no embedding request (count via mock or log).
- [ ] 4.2 Docs: configuration and indexing pages rewritten for profiles.
- [ ] 4.3 `just format`, clippy, `just test`, `openspec validate --strict`.
