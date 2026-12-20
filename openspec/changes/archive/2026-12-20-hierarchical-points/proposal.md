## Why

Chunk vectors miss questions whose answer is an equation, a figure or a table:
- **Equation-seeking:** "the loss function for X". General embedding models handle raw LaTeX poorly, while a natural-language description of the equation embeds well.
- **Figure-seeking:** "the plot comparing reconstruction error across methods". The answer is an image, and its caption is often terse.
- **Table-seeking:** "the results on dataset Y". The answer is a table whose rows say more than the passage around it.

Phase 1 built element points and measured them (`docs/benchmarks.md`, section on element points). Figure and table points answered figure and table questions better than passages; equation points needed descriptions and still did not beat passages. Fused into the chunk profile with RRF, element hits only competed with the chunks that hold them and moved the results by about one query.

So elements should strengthen the passages they belong to rather than compete with them: every element point is linked to its parent chunk, an element match leads to that chunk, and the reranker reads parent chunks.

Assumption, from the user: any model reachable over an API through some provider is available. So the gap for image vectors is adapters per API family, not model availability.

## What Changes

- **Element points** (built in phase 1): one point per display-equation run, figure and table, with labels, LaTeX, caption or table text, image entry, page and box.
- **A group key.** Every chunk and element point carries `index.chunk_id`, the ID of the chunk that holds it (its own, for a chunk).
- **Grouped search.** A profile that prefetches element vectors fuses one prefetch per kind, groups the result by `index.chunk_id` (in Laboro, see design D7), and returns chunks with the elements that matched; the reranker reads chunk text.
- **One description per element**, used in the element's point and folded into its chunk, with prompts per kind and a vision model for figures; the chunk-level `equations`, `tables` and `figures` targets go.
- **Named chat models** (`[models.*]`) and one enrichment table per target, so each target picks its model. **BREAKING** for `[enrichment]`.
- **Figure image vectors** through embedding endpoints that accept images, and reranker response shapes `cohere` and `tei`.
- **A larger evaluation set**: several graded relevant passages per query, an element check and dev/test splits, with a guide in the documentation.

Split off: page points are the change `page-points`; multivector rescoring and learned sparse vectors are the change `multivector-rescoring`.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: levels `equation`, `figure`, `table`; vector type `image`; element `parts` and `preceding`; `element_descriptions`; `[models.*]` and `[enrichment.TARGET]`; `image` and `vision` capabilities; reranker `api`.
- `semantic-point-payload`: element points; usage per enrichment target and image tokens.
- `semantic-search`: grouped search with matched elements; rerank over chunk text.
- `semantic-index-sync`: evaluation format; enrichment per target with one description per element; request limits per chat model.
- `semantic-usage`: image tokens; enrichment spend per target and model.

## Impact

- `src/semantic/` (elements from the chunker's units, element payloads and hits, adapters, image loading from the result ZIP), `src/semantic/enrich.rs` (per-element descriptions), search, eval matching.
- **Privacy:** hosted providers receive figure images and the text of the user's papers. The configuration docs say so next to the adapters.
- Builds on `embedding-profiles` and `retrieval-profiles`. Phased as in the design, each phase measured before the next.
