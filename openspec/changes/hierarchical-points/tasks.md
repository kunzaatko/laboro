## 1. Phase 1: element points (built before this design)

- [x] 1.1 Element extraction from chunk units; element payload; IDs.
- [x] 1.2 Enrichment target `elements` (per-element descriptions, cached).
- [x] 1.3 Element vectors and hits; measure.
- [x] 1.4 Verify provider APIs for image input and rerank shapes (2026-12-19).

## 2. Evaluation set and guide (D11)

- [x] 2.1 Query format: several relevant passages with optional `grade`, `element`, `split`; `index eval --split`; metrics with graded relevance and the element share.
- [x] 2.2 `docs/evaluation.md` in the advanced documentation (D11 topics); benchmarks page links it.

## 3. Hierarchy (D4–D7)

- [x] 3.1 `index.chunk_id` on chunk and element points with a keyword payload index; drop `element.chunk_ordinal`.
- [x] 3.2 Equation runs and `labels` (D5); context part `preceding`; dense equation vectors require a `description` part (D6).
- [x] 3.3 Grouped search: groups by `index.chunk_id` (in Laboro, see D7 as built), parent fetch, `matched` on chunk hits, `group_by_item` after grouping; remove standalone element hits.
- [x] 3.4 Rerank text part `element_descriptions`.
- [x] 3.5 Measure: hybrid chunk profile against the same plus equation, figure and table prefetches, grouped, with and without rerank. Without rerank: Phase 3 results; with Cohere Rerank 5 Pro and Fast through OpenRouter: Rerank results.

## 4. Enrichment per target (D8–D9)

- [x] 4.1 `[models.*]` chat endpoints; `[enrichment.TARGET]` tables; remove the flat `[enrichment]` keys and the chunk-level `equations`, `tables`, `figures` targets.
- [x] 4.2 Prompts per element kind; vision input for figures; cache key and fingerprint per target (D9).
- [x] 4.3 Measure: descriptions folded into chunks and in element points, against phase 3 (Phase 4 results; `deepseek-v4.1-flash`, figures also `glm-5.3-flash`).

## 5. Figure image vectors and rerankers (D3, D10)

- [x] 5.1 Verify OpenRouter's embeddings image input and rerank response; `image = true` on embedding endpoints; `type = "image"` figure vectors.
- [x] 5.2 Reranker `api` = `cohere` | `tei` response shapes.
- [ ] 5.3 Measure: figure image vectors on figure queries; local reranker against Cohere through OpenRouter. Image vectors and Cohere through OpenRouter measured (Phase 5 results, Rerank results); the local reranker is open: none is installed.

## 6. Each phase

- [x] 6.1 Spec deltas updated to the phase as built; docs (configuration with the privacy note, search, benchmarks); `just format`, clippy, `just test`, `just docs-build`, `openspec validate hierarchical-points --strict`.
