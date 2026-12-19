## Phases

Each phase adds an index or vectors and a profile, and is scored with `index eval --all-profiles` on queries of the matching `kind`. A phase that does not improve its query kind is documented and not made a default.

1. **Element points, text only.** Equation, figure and table points, with `content`, `description` and `context` vectors. This needs only the existing `openai` adapter and per-element enrichment.
2. **Image vectors** on figure and table points (multimodal endpoint).
3. **Multivector rescoring:** ColBERT over chunks, as a rescore stage in a hybrid profile.
4. **Page points:** page text vector; page image vector or ColPali multivector over rendered pages.

## Decisions

### D1. Elements come from the chunker's units

The chunker already keeps each display equation, figure and table as an atomic unit, with its label, LaTeX or caption, image entry, page and box (see `science-aware-chunking`), and resolves cross-references to them. Element points reuse those units, so an element point and the chunk that contains it agree. The chunk's ordinal goes in the element payload for parent-child lookup.

### D2. Descriptions are enrichment

A new enrichment target `elements` asks the chat model to describe each equation (variables and what it expresses), figure (what is plotted and the takeaway) and table (what it compares). The answer is cached per element, keyed like chunk enrichment.
- **Where descriptions go:** in an element vector's `description` part.
- **Optionally also in the chunk:** `context = ["element_descriptions"]` folds them into chunk vectors too, so the eval can compare a separate point with the folded variant. The research input names that comparison.
- **Keyword search keeps the symbols:** the raw LaTeX stays in `content` and in `bm25` vectors.

### D3. Adapters declare capabilities

Checked against each provider's API reference on 2026-12-19 (task 2.1; sources in the research notes of that date):

| Adapter | Dense text | Dense image | Multivector | Sparse | Rerank response |
|---|---|---|---|---|---|
| `openai` | yes | no (OpenAI takes text only) | no | no | `results[].relevance_score` |
| `vllm` | yes | `messages` on `/v1/embeddings` (model chat template) | `POST /pooling`, `task = "token_embed"` (ColBERT, ColPali, ColQwen) | no (BGE-M3 token weights need the tokenizer) | `results[].relevance_score` |
| `jina` | yes | `{"image": …}` (v4, v5, clip-v2) | `return_multivector` (v4: text and images; colbert-v2: text) | no | `results[].relevance_score` |
| `voyage` | yes | `/v1/multimodalembeddings`, data URLs | no | no | `data[].relevance_score` |
| `cohere` | yes | `/v2/embed` `images`, data URIs | no | no | `results[].relevance_score` |
| `tei` | yes | no | no | `/embed_sparse` (SPLADE) | bare array of `{index, score}` |

- **Query side:** image and multivector models embed the text query with the same model and endpoint; only the query flag differs (`task` for Jina, `input_type` for Voyage and Cohere, the checkpoint's own prompt for vLLM).
- **Rerank shapes:** the reranker reads three response shapes by adapter. Today it reads only `results[]` with `relevance_score`, which Voyage and TEI do not return.
- **Not adapters:** Ollama serves text embeddings only. Infinity v3 and llama.cpp mirror the `tei` and `vllm` shapes, and their licences or model support are left to the user.

Configuration validation uses the table: an `image` vector on an adapter without image support fails at load, naming both.

### D4. Multivectors only rescore

Multivectors are large: one vector per token or image patch, so a ColPali page is about 1,000 vectors of 128 dimensions.
- **Storage:** they get `MaxSim` comparison and `hnsw_config.m = 0`, so no graph is built.
- **Querying:** a profile uses one in `rescore = { vector, candidates }`. The prefetch stages produce candidates, and the multivector orders them. Qdrant's Query API does this in the same request.
- **Disk:** the embedding cache stores multivectors too, so a rebuild sends nothing. The size estimate goes in the docs.

### D5. Page images: render locally

MinerU 4.4.6 returns no page renders: its result ZIP holds `markdown.md`, the JSON files and `images/` with figure, chart, table and equation crops only, and `/v1/tasks` has no render option. So page images need a renderer in Laboro.

| Crate | Licence | Fit |
|---|---|---|
| `hayro` 0.10 | Apache-2.0 OR MIT | Pure Rust, no system library, MSRV 1.92; robustness on hostile files still maturing |
| `pdfium-render` | MIT/Apache | Reference quality; needs libpdfium at run time or a per-platform static build |
| `mupdf`, `pdfium` (pdfium-rs) | AGPL-3.0, GPL-3.0 | Ruled out by licence |

Decision: page text points first (phase 4.1). For page images, `hayro` behind a cargo feature, rendering in `spawn_blocking` with a page-size cap, unless its output fails on the test library; then `pdfium-render`.

Storage, at float32: a ColPali-style page is 700–1,030 vectors of 128 dimensions, 360–530 KB per page. Qdrant's PDF tutorial keeps a mean-pooled version (about 32 vectors per page) for the first stage and the full multivector with `m = 0` for rescoring only.

### D6. Profiles for the model

`config init` adds commented examples, and the docs suggest descriptions:
- `equations`: "an equation or formula by what it computes";
- `figures`: "a figure or table by what it shows; hits link the image";
- `pages`: "a page by its visual layout or diagrams".

The retrieval-profiles resource marks which hits carry images.

## Risks

- **Cost:** per-element enrichment multiplies LLM calls by the number of elements. The `elements` target is opt-in, and its eval decides whether it stays.
- **Provider drift:** provider APIs change, and adapters are small and tested with httpmock plus one live smoke test each.
- **Storage:** image and multivector storage dominate, as in D4.
