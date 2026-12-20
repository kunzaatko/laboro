## Context

The main retrieval unit stays the enriched chunk of about 1,600 characters, which measured best. Equations, figures and tables get their own points so that a query can match them sharply, but a match always leads back to the chunk that holds the element: the model receives passages, and the reranker reads passages. This follows the design session of 2026-12-19 (small-to-big retrieval with a group key on every point, one prefetch per point kind, fusion by rank, grouping by chunk, a cross-encoder over the grouped chunks) and the phase 1 measurement below.

Out of scope: page points (`page-points`), multivectors and learned sparse vectors (`multivector-rescoring`), and new retrieval profiles. Element vectors only feed the main chunk profile.

## Phases

Each phase is measured with `index eval` on the evaluation set before the next one starts (D11). A phase that does not improve its query kinds without hurting the others is documented and not made a default.

1. **Evaluation set and guide** (D11). First, so that the larger query set can be written while the rest is built.
2. **Hierarchy** (D4–D7): `index.chunk_id`, equation runs, grouped search with matched elements, rerank over parent chunks. Measured with the existing descriptions.
3. **Enrichment per target** (D8–D9): named chat models, one table per target, one description per element with prompts per kind, a vision model for figures. Replaces the chunk-level `equations`, `tables` and `figures` targets.
4. **Figure image vectors and rerankers** (D10, D3): image input for embedding endpoints, the reranker response shapes; measured with a local reranker and with Cohere through OpenRouter.

## Decisions

### D1. Elements come from the chunker's units

The chunker keeps each display equation, figure and table as an atomic unit with its label, LaTeX or caption, image entry, page and box (`science-aware-chunking`), and resolves cross-references to them. Element points reuse those units, so an element point and the chunk that holds it agree.

### D2. One description per element, used twice

A description is generated once per element and cached (D9). It is used in two places:
- **In the element's own point**, as the `description` part of its vectors.
- **In the chunk that holds it**, through the chunk context line `element_descriptions`: the enriched chunk of the user's measured setup.

The chunk-level targets `equations`, `tables` and `figures`, which explained a chunk's elements in one answer, are removed: they paid for the same work a second time. The chunk-level `context` target stays. The enriched chunk text changes, so the baseline is measured again in phase 3.

### D3. Adapters and capabilities

Only what this change uses is built. Hosted models are reached through OpenAI-compatible endpoints (OpenRouter serves Cohere, Gemini and Nemotron embeddings, and Cohere rerank); the other adapters checked on 2026-12-19 stay in `multivector-rescoring`.
- **Image input** is a capability of an embedding endpoint, declared with `image = true` on `[embeddings.NAME]`, since an OpenAI-compatible URL says nothing about the model behind it. The request shape follows OpenRouter's embeddings API, verified against its reference when phase 4 starts.
- **Vision** is a capability of a chat model, declared with `vision = true` on `[models.NAME]` (D8). Images are sent as `image_url` content parts with a data URL.
- **Rerank response shapes.** `[rerankers.NAME].api` is `cohere` (`results[].relevance_score`: Cohere, Jina, vLLM, llama.cpp in Jina mode, and OpenRouter's rerank, to be verified) or `tei` (a bare array of `{index, score}`: TEI, Infinity, llama.cpp in TEI mode).

Validation: an `image` vector on an endpoint without `image = true`, or a `figures` target on a model without `vision = true`, fails at load, naming both.

### D4. The group key: `index.chunk_id`

Every attachment-level point carries `index.chunk_id`: on a chunk point its own point ID, on an element point the ID of the chunk that holds it. Grouping and filtering use one key with no special cases.
- **Name.** `chunk_id` rather than `parent_id`: the payload already uses "parent" for the Zotero parent item (`zotero.parent_item`, `index.parent_hash`), and the field names what a group resolves to.
- **Computable.** Point IDs are UUIDv5 over library, attachment, fingerprint and ordinal, so an element computes its chunk's ID without a lookup.
- **Indexed** as a keyword payload index, declared with the others in `PAYLOAD_INDEXES`.
- **Replaces `element.chunk_ordinal`.** An element split across chunks (a long table) belongs to its first chunk.
- **Document points** (one per Zotero item) carry no `chunk_id`; they are outside the hierarchy.

### D5. Element units

- **Equations: one point per run.** A run is a sequence of consecutive display-equation blocks in one chunk with no other block between them: MinerU often splits an aligned system into several blocks. `content` is the LaTeX of the run, one block per line, and `labels` lists the run's equation numbers.
- **Figures:** an `image` or `chart` block with a caption; captionless panels before it join it (labels and image from the captioned block, the box is the union).
- **Tables:** a `table` block with any text; `content` is the table text and caption.
- **Not elements:** inline math, captionless images no caption follows, and anything in bibliography chunks.
- **Labels** are a list (`labels`) for every kind, numbers without parentheses, as the cross-reference resolver writes them.

### D6. Element vectors

An element vector composes its text from `parts` and `context`:
- `parts`: `description` and `content` (LaTeX run, caption or table text), in the configured order.
- `context`: `title`, `abstract`, `headings` and the new `preceding`: the text just before the element in its chunk, from the last sentence boundary, at most 300 characters.

The equation text of the design session, `{description}. Equation: {LaTeX}. Context: {headings} — {sentence before}`, is `parts = ["description", "content"]` with `context = ["headings", "preceding"]`. Its variant with LaTeX only in the keyword vector is a second vector definition, not new code. A dense element vector never embeds bare LaTeX alone: `parts = ["content"]` on an equation vector without a `description` part fails at load. A BM25 vector may.

### D7. Grouped search

A profile that prefetches any element vector returns chunks:
1. **One request.** The prefetches (one per vector, each with its own `candidates`, which gives each point kind a quota) are fused by weighted RRF, and the fused list is grouped by `index.chunk_id` with Qdrant's query groups (`/points/query/groups`): `limit` groups of up to three hits each. Checked on Qdrant 1.20: grouping applies after nested, weighted prefetches.
2. **Parents.** Chunks whose own point is not among their group's hits are fetched by ID in one call.
3. **Rerank** (when configured) scores the chunk text composed from the rerank `text` parts, which gain `element_descriptions`; bare elements never reach the reranker.
4. **Hit.** A chunk hit as today, plus `matched`: the elements among its group's hits (kind, labels, content, description, page) with, for figures and tables, the image resource URI. The model sees why a chunk was returned and can open the figure.

A group's score is its best member's fused score, or the reranker's score after reranking. `group_by_item` still applies, after the chunk grouping. Profiles without element prefetches are unchanged and their hits have no `matched`.

**As built: grouping is Laboro's, not Qdrant's** (step 1 could not work). On Qdrant 1.20.3, `/points/query/groups` over a fusion query does not group the fused list: it fuses again for each group it adds, with the points of the groups already taken filtered out of the prefetches, so later groups are ranked by a different fusion. Observed: a point at rank 25 of one prefetch scored 0.522 above a fused 0.5; results changed with `limit`; recall@1 fell from 0.646 to 0.500 and recall@20 from 1.000 to 0.958. Laboro therefore runs the fused query once with `limit` equal to the sum of the prefetches' `candidates` (every point fusion can return), groups the points by `index.chunk_id` in fused order (up to three per group), keeps the first `limit` groups (all of them under `group_by_item`), and then fetches missing parents in one call. It costs one query plus one retrieve, as planned. The existing `group_by_item` on a fusion profile goes through the same Qdrant groups and has the same defect; it is out of this change's scope and filed separately.

Other as-built details:
- The chunk payload gains `chunk.element_descriptions` (the descriptions of the chunk's elements), so that the rerank `text` part `element_descriptions` reads the point it scores without another lookup.
- `matched` lists the elements of the group in fused order; `labels` is omitted when an element has none (an unnumbered table).
- Element `parts` keep their configured order (D6); `context` lines come first in their fixed order (title, abstract, headings, preceding), then the parts, as for chunk vectors, so the design session's text reads `{headings}\n{sentence before}\n\n{description}\n\n{LaTeX}` rather than ending in the context. Chunk vectors reject `preceding`; element vectors reject `enrichment`, `element_descriptions` and `references`.
- Equation runs join only blocks that follow each other directly in one chunk; a run's box is the union of its blocks.
- `CHUNKER_VERSION` is bumped with `PAYLOAD_VERSION`, since runs and bibliography change the element output.

### D8. Named chat models

Chat endpoints become named like embedding endpoints:
- `[models.NAME]`: `base_url`, `model` (required), `api_key_env`, `vision` (default false), `reasoning_effort` (optional, sent as is: hosted reasoning models think by default, which multiplies output tokens and latency for a three-sentence description), `concurrency` (1–64, default 4), `timeout_seconds` (default 120) and `price` (`input`, `output`, `cached`, `cache_write`).
- `[enrichment.TARGET]`, one table per target, `TARGET` from `context`, `equations`, `figures`, `tables`: `model` (required, a `[models.*]` name) and `window_chars` (the surrounding text given to the model; default 6,000 for `context`, 1,500 for the element targets). A target is enabled by its table; with no tables, enrichment is disabled.
- The former flat `[enrichment]` keys fail loading. The configuration of this tool may break; no migration hint is given.

### D9. Prompts and the description cache

Prompts are built in and versioned, as now: there is little prompt engineering to expect, and a configurable prompt would key the cache by its text.
- **Equations:** the LaTeX run, the surrounding text and the heading path; the answer states what the equations express and what each symbol means, in plain sentences without LaTeX.
- **Figures:** the image crop (a vision model), the caption and the surrounding text; the answer gives the chart type, axes and units, key values and trends, and questions the figure answers.
- **Tables:** the table text and caption; the answer says what the table compares and its main finding.
- **Context:** unchanged.

Measured candidates (user, 2026-12-20; models and prices read from the providers' model lists that day):
- **Text and figures:** `deepseek-v4.1-flash` on Neuralwatt (`https://api.neuralwatt.com/v1`; vision; $0.15 in, $0.60 out, $0.015 cached per million; reasoning on by default, `none` accepted). Its `-flex` variant costs 0.65× and may wait for capacity, which suits batch indexing.
- **A GLM vision model:** `glm-5.3-flash` on Neuralwatt (vision; $0.15 in, $0.50 out; reasoning mandatory, `low` at least) or `z-ai/glm-4.6v` on OpenRouter ($0.30 in, $0.90 out).
- **Image vectors:** `cohere/embed-5-fast` on OpenRouter ($0.08 per million text tokens, $0.40 per million image tokens).

The cache key is the target, model, prompt version and a hash of the inputs (including the image bytes), so indexes share descriptions and a model change regenerates only its target. The fingerprint covers each enabled target's model and prompt version.

### D10. Figure image vectors

`type = "image"` on a `figure`-level vector embeds the figure's crop from the MinerU result ZIP through an endpoint with `image = true`; the query is embedded as text by the same endpoint and model. A figure point holds both its text vector and its image vector, so the profile prefetches each. Image tokens are recorded in `index.usage` separately from text tokens, and `[embeddings.NAME].price` gains `image` (per million image tokens), since providers price them differently (Cohere Embed 5 Fast on OpenRouter: 0.08 text, 0.40 image).

### D11. The evaluation set

The answer unit is the chunk, since grouped search returns chunks: the query fields `item_key` or `attachment_key`, `pages` and `contains` keep their meaning, and phase 1's element-level matching goes away. The format gains:
- **Several relevant passages** per query, each optionally graded (`grade` 1–3, default 1), for nDCG with graded relevance; a query's first relevant hit gives its MRR.
- **`element`** (optional, e.g. `"equation 3"`, `"figure 2"`): reported separately as the share of queries whose element is in a relevant hit's `matched`.
- **`split`** (`dev` or `test`, default `dev`) and `index eval --split` (`dev`, `test` or `all`, default `dev`, so the test queries run only when asked for): tune on `dev`, confirm on `test`.

As built: the first passage stays inline (the former single-target fields), more come as `[[query.relevant]]`; nDCG@10 uses linear gains (the grade) and credits each passage once, at its first hit, so a one-passage query scores `1 / log2(1 + rank)` as before; `element@10` counts relevant hits in the first 10.

A guide in the advanced documentation (`docs/evaluation.md`) covers writing queries from reading the papers rather than from the index, LLM-drafted queries and their bias toward the text's own wording, query kinds and plain-text queries that guard against element prefetches pushing good chunks down, graded labels, the run-to-run noise measured so far (about one query at rank 1), how many queries a difference needs before it means something, ablating one change at a time, and keeping the query file private.

## Phase 1 record

Element points were built before this design and measured on the 48 evaluation queries against the hybrid chunk profile:
- Figure and table points alone, on figure and table queries, raised recall@1 from 0.500 to 0.875 (8 queries) and from 0.600 to 1.000 (5 queries), from captions and table text alone.
- Equation points alone did not beat chunks (MRR 0.746 against 0.761) and needed descriptions to get there (LaTeX alone: 0.573).
- Folding element descriptions into the chunk vector gave the best hybrid result (recall@1 0.750 against 0.667, MRR 0.858 against 0.805).
- Fusing element vectors into the hybrid profile without grouping changed results by about one query: element hits competed with the chunks that hold them, which D7 removes.

## Phase 3 results

Measured on 2026-12-20 with the 48 evaluation queries (all `dev`, none with `element`), limit 20, on the phase 1 papers (collection `eval_hier`, 8 attachments: 372 chunks, 52 equation runs where phase 1 had 57 single equations, 57 figures, 12 tables). Chunk vectors: dense `qwen3-embedding:0.6b` (Ollama) over the enriched chunk and BM25 over the text. Element descriptions: the phase 1 `elements` target with `gemma4:e2b`. Element vectors: equation dense (`parts = ["description", "content"]`, `context = ["headings", "preceding"]`) and BM25 over the LaTeX; figure and table dense (`description`, `content`; `title`, `headings`). Profiles: `hybrid` (chunk dense and BM25, 50 each, RRF); `hy-eq` adds the two equation prefetches, `hy-figtab` the figure and table prefetches, `hy-all` all four, 20 candidates each. No rerank: no local reranker was available (none installed, nothing serving), so rerank is measured with phase 5.

| Run | Profile | R@1 | R@5 | R@10 | R@20 | MRR | nDCG@10 | ms (mean / p95) |
|---|---|---|---|---|---|---|---|---|
| 1 | hybrid | 0.646 | 0.979 | 0.979 | 1.000 | 0.794 | 0.840 | 39 / 47 |
| 1 | hy-eq | 0.646 | 0.979 | 1.000 | 1.000 | 0.790 | 0.843 | 50 / 56 |
| 1 | hy-figtab | 0.646 | 0.958 | 0.979 | 1.000 | 0.787 | 0.834 | 51 / 62 |
| 1 | hy-all | 0.583 | 0.958 | 0.979 | 1.000 | 0.756 | 0.811 | 57 / 61 |
| 2 | hybrid | 0.667 | 0.979 | 0.979 | 1.000 | 0.805 | 0.848 | 42 / 47 |
| 2 | hy-eq | 0.625 | 0.979 | 1.000 | 1.000 | 0.778 | 0.834 | 52 / 59 |
| 2 | hy-figtab | 0.667 | 0.958 | 0.979 | 1.000 | 0.795 | 0.840 | 49 / 57 |
| 2 | hy-all | 0.646 | 0.958 | 0.979 | 1.000 | 0.784 | 0.832 | 57 / 62 |

Recall@1 by kind (run 1 / run 2):

| Kind (queries) | hybrid | hy-eq | hy-figtab | hy-all |
|---|---|---|---|---|
| equation (19) | 0.632 / 0.632 | 0.632 / 0.579 | 0.632 / 0.632 | 0.526 / 0.632 |
| notation (9) | 0.667 / 0.778 | 0.667 / 0.667 | 0.667 / 0.778 | 0.556 / 0.667 |
| figure (8) | 0.500 / 0.500 | 0.500 / 0.500 | 0.500 / 0.500 | 0.500 / 0.500 |
| table (5) | 0.600 / 0.600 | 0.600 / 0.600 | 0.600 / 0.600 | 0.600 / 0.600 |
| method (4) | 0.750 / 0.750 | 0.750 / 0.750 | 0.750 / 0.750 | 0.750 / 0.750 |
| concept (3) | 1.000 / 1.000 | 1.000 / 1.000 | 1.000 / 1.000 | 1.000 / 1.000 |

Equation recall@10 is 0.947 for `hybrid` and `hy-figtab`, 1.000 for `hy-eq`; every other kind is at 1.000 in every profile.

What it says:
- **No profile beats the baseline.** Every difference is within the run-to-run noise (the baseline itself moved by one query at rank 1 between the two runs). Against `hybrid` per query, `hy-eq` was better on 2–3 queries and worse on 5–7, `hy-figtab` better on none and worse on 4–5.
- **Equation prefetches recover the hardest equation query** (rank 11 to 4) and lift equation recall@10 to 1.000, but move some rank-1 hits to rank 2, so MRR does not rise.
- **Figure and table prefetches add nothing here**: the baseline already finds every figure and table query in its top 10, and with the group scored by its best member an element alone in one prefetch fuses to at most 0.5, below a chunk ranked high by both chunk prefetches.
- **Scoring a group by the sum of its members** (an unbuilt variant, tried once) helped the element kinds (table recall@1 1.000, figure 0.625, equation 0.684) but crowded out notation queries (0.333) and lowered recall@1 overall to 0.583: the crowding risk below, measured.
- The element-level matching of phase 1 (figure recall@1 0.875) is not comparable: there an element hit counted, here only the chunk it leads to.

Proposed reading, for the user to decide: element prefetches stay opt-in (commented out in the sample), and tasks 4 (descriptions folded into chunks) are measured against `hybrid`. The larger query set, with `element` fields, should repeat this before anything becomes a default.

## Risks

- **Cost:** element descriptions multiply chat requests by the number of elements (about 125 for 8 papers in phase 1); figure descriptions send images. Targets are opt-in per kind, and each phase's measurement decides what stays.
- **Crowding:** element prefetches can push good chunks down on plain-text queries. Per-kind quotas, rank fusion and the plain-text queries of the evaluation set guard against it.
- **Small evaluation set:** the phase 1 differences are a few queries; decisions wait for the larger set.
- **Provider drift:** request shapes are tested with httpmock; one live smoke test per provider shape when a key is available.
