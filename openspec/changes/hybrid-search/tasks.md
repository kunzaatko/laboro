## 1. Configuration

- [ ] 1.1 Add the `[search]` namespace (`mode`, `fusion`, `rrf_k`, `candidates`, `keyword_language`, `keyword_stopwords`) with defaults and validation, and add it to the strict namespace list.

## 2. Collection

- [ ] 2.1 Declare the BM25 text index on `chunk.text` in `PAYLOAD_INDEXES`, with parameters built from `[search]`.
- [ ] 2.2 Make `ensure_collection` re-declare a text index whose parameters differ from the desired ones. Test the parameter comparison as a pure function.

## 3. Search

- [ ] 3.1 Implement keyword and hybrid queries in `QdrantStore`: prefetches carrying the filter, RRF with optional `k`, DBSF, and the filter at the top level.
- [ ] 3.2 Add mode selection to `Searcher`: the configured default, a per-call override, the query prefix only for dense, and the server version check with its errors.
- [ ] 3.3 Add the optional `mode` input to `zotero_semantic_search`, update the `score` documentation, and update the tool-surface snapshot.
- [ ] 3.4 Add `index eval --mode`, and report the mode in the table and the JSON.
- [ ] 3.5 Add an ignored live test against Qdrant 1.20 covering keyword and hybrid queries with a filter.

## 4. Documentation

- [ ] 4.1 Update the point-schema and filtering documentation resources, the README (`[search]`, modes, Qdrant 1.20), ARCHITECTURE.md and AGENTS.md where they describe search.

## 5. Evaluation and defaults

- [ ] 5.1 Index the MCP Test library on Qdrant 1.20.3, run the D8 variants, record the results in design.md, and set the defaults.

## 6. Verification

- [ ] 6.1 Pass fmt, clippy, `cargo nextest run --profile ci`, the default profile and `openspec validate hybrid-search --strict`.
