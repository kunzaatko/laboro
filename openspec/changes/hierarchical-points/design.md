> **Design under discussion with the user: parent-chunk grouping, shared prefetch, equation treatment and configuration grammar will be rewritten.**

## Phases

Each phase is scored with `index eval --all-profiles` on queries of the matching `kind`. A phase that does not improve its query kind is documented and not made a default.

1. **Element points, text only.** Equation, figure and table points, with `content`, `description` and `context` vectors. This needs only the existing `openai` adapter and per-element enrichment.
2. **Image vectors** on figure points (multimodal endpoint).

## Decisions

### D1. Elements come from the chunker's units

The chunker already keeps each display equation, figure and table as an atomic unit, with its label, LaTeX or caption, image entry, page and box (see `science-aware-chunking`), and resolves cross-references to them. Element points reuse those units, so an element point and the chunk that contains it agree. The chunk's ordinal goes in the element payload for parent-child lookup.

### D2. Descriptions are enrichment

A new enrichment target `elements` asks the chat model to describe each equation (variables and what it expresses), figure (what is plotted and the takeaway) and table (what it compares). The answer is cached per element, keyed like chunk enrichment.
- **Where descriptions go:** in an element vector's `description` part.
- **Optionally also in the chunk:** `context = ["element_descriptions"]` folds them into chunk vectors too, so the eval can compare a separate point with the folded variant. The research input names that comparison.
- **Keyword search keeps the symbols:** the raw LaTeX stays in `content` and in `bm25` vectors.

### D3. Adapters declare capabilities

Checked against each provider's API reference on 2026-12-19 (task 2.1; sources in the research notes of that date). Only image input and the rerank response shape belong to this change; the multivector and sparse columns of that check are in `multivector-rescoring`.

| Adapter | Dense text | Dense image | Rerank response |
|---|---|---|---|
| `openai` | yes | no (OpenAI takes text only) | `results[].relevance_score` |
| `vllm` | yes | `messages` on `/v1/embeddings` (model chat template) | `results[].relevance_score` |
| `jina` | yes | `{"image": …}` (v4, v5, clip-v2) | `results[].relevance_score` |
| `voyage` | yes | `/v1/multimodalembeddings`, data URLs | `data[].relevance_score` |
| `cohere` | yes | `/v2/embed` `images`, data URIs | `results[].relevance_score` |
| `tei` | yes | no | bare array of `{index, score}` |

- **Query side:** image models embed the text query with the same model and endpoint; only the query flag differs (`task` for Jina, `input_type` for Voyage and Cohere, the checkpoint's own prompt for vLLM).
- **Rerank shapes:** the reranker reads three response shapes by adapter. Today it reads only `results[]` with `relevance_score`, which Voyage and TEI do not return.
- **Not adapters:** Ollama serves text embeddings only. Infinity v3 and llama.cpp mirror the `tei` and `vllm` shapes, and their licences or model support are left to the user.

Configuration validation uses the table: an `image` vector on an adapter without image support fails at load, naming both.

### D6. Element profiles withdrawn

The former D6 suggested profiles for the model (`equations`, `figures`, `tables`). The user withdrew them: no new profiles before the main chunk profile is tuned, and element vectors will only feed it as extra prefetches. `config init` keeps the element vector examples and no element profile examples.

### D7. What phase 1 settled

Implementing phase 1 decided details that D1 and D2 left open:
- **One element per block with text.** An element is one MinerU block: an `equation` block (a display equation) with LaTeX, an `image` or `chart` with a caption, or a `table` with any text. Captionless image blocks before a captioned figure are its panels: they join it (the label and image come from the captioned block, the box is their union). A captionless image no caption follows is no element, since it has nothing to embed in phase 1.
- **Equations have no `image`.** MinerU crops display equations too, but the crop of LaTeX adds nothing to a text point; the field stays for figures and tables, and phase 2 embeds figure crops.
- **Labels without parentheses.** `label` is the number the cross-reference resolver uses (`3`, not `(3)`), so an element and a `chunk.references` entry match by label.
- **Extra fields.** `heading_path` (the holding chunk's, so a hit shows where it is without a lookup) and `ordinal` (the element's position in the attachment, part of its point ID). An element split across chunks (a long table) is one point, held by its first chunk.
- **`parts`.** Element vectors choose `parts = ["content", "description"]` (the default, both) and `context = ["title", "headings"]`. An unenriched element's `description` part is empty, so the same vector works with or without enrichment.
- **Description usage.** A description's tokens count toward the enrichment usage of the chunk that holds the element (`index.usage.enrichment` of the chunk point), since enrichment runs per chunk and is cached per element. An index with element vectors but no chunk vectors therefore records no enrichment usage on its points; the usage log still records the requests.
- **Fingerprint.** The fingerprint covers every attachment-level vector definition (chunk and element) in configuration order. An index of chunk vectors only keeps its fingerprint, so neither `PAYLOAD_VERSION` nor `CHUNKER_VERSION` changes: existing chunk and document payloads are unchanged.
- **Two-step search** (`documents`) restricts any attachment-level prefetch (chunk or element), not only chunk prefetches.
- **One element kind per profile.** An element point has only its own kind's vector, so RRF over two element kinds interleaves unrelated lists and ties their first hits, and the measurement saw the order of those ties change from run to run.
- **Eval matching.** A query names an item or attachment, pages and an optional `contains` substring of the answer. An element hit matches when its item or attachment matches, its `element.page` is one of the query's pages, and `contains` (when set) occurs in the text of the chunk that holds the element, its content or its description; the chunk text is fetched by `(attachment, chunk_ordinal)`. Matching against the holding chunk keeps queries written for passages valid for elements: the element is the answer when its chunk is.

### Phase 1 results

Measured on the 48 evaluation queries (`docs/benchmarks.md`, section on element points), against the hybrid chunk profile (dense with title and headings, plus BM25):
- Figure and table points alone, on figure and table queries, raised recall@1 from 0.500 to 0.875 (8 queries) and from 0.600 to 1.000 (5 queries), with captions and table text alone; descriptions changed nothing there.
- Equation points alone did not beat chunks on equation queries (MRR 0.746 against 0.761, recall@10 0.842 against 0.947), and needed descriptions to get there (LaTeX alone: MRR 0.573).
- Folding element descriptions into the chunk vector gave the best hybrid result (recall@1 0.750 against 0.667, MRR 0.858 against 0.805), but the same vector alone was worse than the plain dense one; one query moves recall by 0.021.
- Fusing element vectors into the hybrid profile changed results by about one query.

Nothing becomes a default: the element vectors stay commented examples in `config init` (D6: no element profiles), and the `elements` target stays opt-in. Caption-only figure and table vectors need no enrichment, which makes them the cheapest element vectors to keep.

## Risks

- **Cost:** per-element enrichment multiplies LLM calls by the number of elements. The `elements` target is opt-in, and its eval decides whether it stays.
- **Provider drift:** provider APIs change, and adapters are small and tested with httpmock plus one live smoke test each.
- **Storage:** an image vector adds one dense vector per figure, small next to the chunk vectors.
