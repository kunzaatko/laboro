## Why

Text vectors over chunks miss three kinds of question that research libraries get:
- **Equation-seeking:** "the loss function for X". General embedding models handle raw LaTeX poorly, while a natural-language description of the equation embeds well.
- **Figure-seeking:** "the plot comparing reconstruction error across methods". The answer is an image, and its caption is often terse.
- **Layout-dependent:** tables, diagrams and pages whose meaning is visual. Late-interaction page embeddings (ColPali-style multivectors) retrieve these without OCR.

The research input suggests these pay off only when such queries exist, so they belong behind the same profile and eval machinery: added as indexes and profiles, measured with query kinds `equation` and `figure`, and offered to the model as profiles it can choose.

Assumption, from the user: any model reachable over an API through some provider is available. So the gap is adapters per API family, not model availability.

## What Changes

- **Element points.** New levels `equation`, `figure` and `table`:
  - one point per display equation, figure or table, with its label, LaTeX or caption, image entry, page, box and the ordinal of the chunk that holds it;
  - text vectors over an element compose `content` (LaTeX, caption, table text), `description` and `context` (title, headings);
  - enrichment gains per-element descriptions (target `elements`), cached like chunk enrichment.
- **Image vectors.** `type = "image"` embeds figure and table crops from the MinerU result ZIP with a multimodal embedding endpoint. The query is embedded as text by the same model.
- **Page points.** Level `page`: one point per PDF page, with a text vector over the page Markdown and, optionally, an image vector or multivector over the rendered page.
- **Multivectors.** `type = "multivector"` covers ColBERT-style text and ColPali-style page images. They are stored with MaxSim and no HNSW graph, and profiles use them only in a `rescore` stage over prefetched candidates.
- **Learned sparse vectors.** `type = "sparse"` comes from an endpoint (SPLADE, bge-m3 sparse), alongside `bm25`.
- **Adapters.** `api` gains `vllm` (image input and multivectors through its pooling endpoint), `jina`, `voyage`, `cohere` and `tei`, and the reranker reads each adapter's response shape. Each adapter declares which vector types and inputs it supports, and the configuration rejects combinations it cannot serve.
- **Hits per level.** Figure and table hits carry the image resource URI and the page link. Equation hits carry the LaTeX and the description.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: vector types `image`, `multivector`, `sparse`; levels `equation`, `figure`, `table`, `page`; adapter capabilities.
- `semantic-point-payload`: element and page points.
- `semantic-search`: rescoring with multivectors; hits per level.

## Impact

- `src/semantic/` (element extraction from the chunker's units, page points, adapters, image loading from the result ZIP, page rendering), `src/semantic/enrich.rs` (per-element descriptions), `src/semantic/qdrant.rs` (multivector and sparse vector params), search, eval kinds.
- **Page rendering:** rendering PDF pages to images needs a PDF renderer. MinerU's result ZIP has figure crops but no page renders. This is the open question in the design.
- **Privacy:** hosted providers receive page images, figures and text of the user's papers. The configuration docs say so next to the adapters.
- Builds on `embedding-profiles` and `retrieval-profiles`. Phased as in the design, each phase measured before the next.
