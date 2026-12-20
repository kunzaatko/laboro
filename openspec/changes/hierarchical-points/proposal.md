## Why

Chunk vectors miss questions whose answer is an equation, a figure or a table:
- **Equation-seeking:** "the loss function for X". General embedding models handle raw LaTeX poorly, while a natural-language description of the equation embeds well.
- **Figure-seeking:** "the plot comparing reconstruction error across methods". The answer is an image, and its caption is often terse.
- **Table-seeking:** "the results on dataset Y". The answer is a table whose rows say more than the passage around it.

Phase 1 built element points and measured them (`docs/benchmarks.md`, section on element points). Figure and table points answered figure and table questions better than passages; equation points needed descriptions and still did not beat passages. Fused into the chunk profile with RRF, element hits only competed with the chunks that hold them and moved the results by about one query.

So elements should strengthen the passages they belong to rather than compete with them: every element point is linked to its parent chunk, an element match leads to that chunk, and the reranker reads parent chunks.

Assumption, from the user: any model reachable over an API through some provider is available. So the gap for image vectors is adapters per API family, not model availability.

## What Changes

- **Element points** (built in phase 1). New levels `equation`, `figure` and `table`: one point per display equation, figure or table, with its label, LaTeX or caption, image entry, page, box, heading path and the ordinal of its parent chunk, the chunk that holds it.
- **Element descriptions** (built in phase 1). Enrichment gains per-element descriptions (target `elements`), cached like chunk enrichment. Element vectors embed them as their `description` part; chunk vectors may fold them in with the context line `element_descriptions`.
- **Figure image vectors.** `type = "image"` embeds the crop of a figure (MinerU `image` and `chart` blocks) from the MinerU result ZIP with a multimodal embedding endpoint. The query is embedded as text by the same model.
- **Rerank over parent chunks.** Element matches are resolved to their parent chunks, and the reranker scores the chunk text, so a passage found through its equation, figure or table is ranked as a passage. The design is under discussion.
- **Adapters.** `api` gains `vllm`, `jina`, `voyage` and `cohere` (image input) and `tei`, and the reranker reads each adapter's response shape. Each adapter declares which vector types and inputs it supports, and the configuration rejects combinations it cannot serve.
- **Element hits.** Element hits carry the element, the page link and, for figures and tables with an image, the image resource URI.

Split off: page points are the change `page-points`; multivector rescoring and learned sparse vectors are the change `multivector-rescoring`.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: levels `equation`, `figure`, `table`; vector type `image`; element `parts`; the chunk context line `element_descriptions`; adapter capabilities.
- `semantic-point-payload`: element points.
- `semantic-search`: element hits; parent-chunk grouping and rerank, specified once the design settles.

## Impact

- `src/semantic/` (elements from the chunker's units, element payloads and hits, adapters, image loading from the result ZIP), `src/semantic/enrich.rs` (per-element descriptions), search, eval matching.
- **Privacy:** hosted providers receive figure images and the text of the user's papers. The configuration docs say so next to the adapters.
- Builds on `embedding-profiles` and `retrieval-profiles`. Phased as in the design, each phase measured before the next.
