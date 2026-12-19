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

### D7. What phase 1 and page text points settled

Implementing phase 1 and task 4.1 decided details that D1, D2 and D5 left open:
- **One element per block with text.** An element is one MinerU block: an `equation` block (a display equation) with LaTeX, an `image` or `chart` with a caption, or a `table` with any text. Captionless image blocks before a captioned figure are its panels: they join it (the label and image come from the captioned block, the box is their union). A captionless image no caption follows is no element, since it has nothing to embed in phase 1.
- **Equations have no `image`.** MinerU crops display equations too, but the crop of LaTeX adds nothing to a text point; the field stays for figures and tables, which phase 2 embeds.
- **Labels without parentheses.** `label` is the number the cross-reference resolver uses (`3`, not `(3)`), so an element and a `chunk.references` entry match by label.
- **Extra fields.** `heading_path` (the holding chunk's, so a hit shows where it is without a lookup) and `ordinal` (the element's position in the attachment, part of its point ID). An element split across chunks (a long table) is one point, held by its first chunk.
- **`parts`.** Element vectors choose `parts = ["content", "description"]` (the default, both) and `context = ["title", "headings"]`. An unenriched element's `description` part is empty, so the same vector works with or without enrichment.
- **Description usage.** A description's tokens count toward the enrichment usage of the chunk that holds the element (`index.usage.enrichment` of the chunk point), since enrichment runs per chunk and is cached per element. An index with element vectors but no chunk vectors therefore records no enrichment usage on its points; the usage log still records the requests.
- **Fingerprint.** The fingerprint covers every attachment-level vector definition (chunk, element, page) in configuration order. An index of chunk vectors only keeps its fingerprint, so neither `PAYLOAD_VERSION` nor `CHUNKER_VERSION` changes: existing chunk and document payloads are unchanged.
- **Page points (D5 option (c)).** A page point holds `page.number` and `page.markdown`, the slice of MinerU's `markdown.md` that `laboro://attachments/{key}/pages/{n}` serves (one function in the outline for both). Pages without text get no point. Page points are written only by an index with a page-level vector, which reads the cached `markdown.md`.
- **Two-step search** (`documents`) restricts any attachment-level prefetch (chunk, element, page), not only chunk prefetches.
- **One element kind per profile.** D6's `figures` profile over figures and tables was split into `figures` and `tables`: an element point has only its own kind's vector, so RRF over two element kinds interleaves unrelated lists and ties their first hits, and the measurement saw the order of those ties change from run to run.
- **Eval matching.** A query names an item or attachment, pages and an optional `contains` substring of the answer. An element hit matches when its item or attachment matches, its `element.page` is one of the query's pages, and `contains` (when set) occurs in the text of the chunk that holds the element, its content or its description; the chunk text is fetched by `(attachment, chunk_ordinal)`. Matching against the holding chunk keeps queries written for passages valid for elements: the element is the answer when its chunk is. A page hit matches on its page number and `contains` against its Markdown.

### Phase 1 and page text results

Measured on the 48 evaluation queries (`docs/benchmarks.md`, "Element and page points"), against the hybrid chunk profile (dense with title and headings, plus BM25):
- Figure and table points alone, on figure and table queries, raised recall@1 from 0.500 to 0.875 (8 queries) and from 0.600 to 1.000 (5 queries), with captions and table text alone; descriptions changed nothing there.
- Equation points alone did not beat chunks on equation queries (MRR 0.746 against 0.761, recall@10 0.842 against 0.947), and needed descriptions to get there (LaTeX alone: MRR 0.573).
- Folding element descriptions into the chunk vector gave the best hybrid result (recall@1 0.750 against 0.667, MRR 0.858 against 0.805), but the same vector alone was worse than the plain dense one; one query moves recall by 0.021.
- Fusing element or page vectors into the hybrid profile changed results by about one query. Page points alone ranked below chunks.

Nothing becomes a default: the element and page vectors and profiles stay commented examples in `config init`, and the `elements` target stays opt-in. Figure and table profiles over caption-only vectors are the candidate for a default once a larger query set confirms them, since they need no enrichment.

## Risks

- **Cost:** per-element enrichment multiplies LLM calls by the number of elements. The `elements` target is opt-in, and its eval decides whether it stays.
- **Provider drift:** provider APIs change, and adapters are small and tested with httpmock plus one live smoke test each.
- **Storage:** image and multivector storage dominate, as in D4.
