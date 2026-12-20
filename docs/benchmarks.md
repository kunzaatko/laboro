---
icon: lucide/gauge
---

# Benchmarks

These measurements chose Laboro's defaults. They come from the design records
of the OpenSpec changes in
[`openspec/changes/archive/`](https://github.com/kunzaatko/laboro/tree/trunk/openspec/changes/archive),
and each table names its source. They are small, single-machine measurements:
read them as evidence for the defaults, not as guarantees for your library, and
measure your own with [`index eval`](indexing.md#index-eval);
[Evaluation](evaluation.md) explains how to write a query set for it and how
large a difference has to be to mean something.

## MinerU tiers

### Parsing time and equations by tier

*Source: `science-aware-chunking` design, "MinerU 4.4.6 benchmark",
2026-12-15.*

Five PDFs, parsed with bounded page ranges on an Apple-silicon Mac with the GPU
(torch/MPS) and `ocr_mode = "auto"`. The machine was heavily loaded during the
run, so the order of the timings is reliable but their absolute values are
inflated.

| Document | Content | Pages |
|---|---|---|
| tang | Monte Carlo note, many display equations | 1-8 |
| gneiting | scoring rules, math-heavy | 1-8 |
| ruusuvuori | tables and figures | 1-8 |
| graham | *Concrete Mathematics*, a book | 300-309 |
| tierney | scanned, no text layer, math-heavy | 1-6 |

Each cell is the parse time in **seconds per page**, followed by the number of
equation blocks with LaTeX / image-only:

| Document | `flash` | `basic` | `standard` | `advanced` |
|---|---|---|---|---|
| tang | 2.9 (0/37) | 23.7 (36/0) | 23.9 (36/0) | 78 (36/0) |
| gneiting | 6.4 (0/36) | 13.8 (38/0) | 21.5 (38/0) | 39 (43/0) |
| ruusuvuori | 1.2 (0/11) | 7.3 (11/0) | 8.0 (11/0) | 23.9 (11/0) |
| graham | 5.7 (0/48) | 28.1 (48/0) | 23.7 (48/0) | 37.6 (54/0) |
| tierney | 12.7 (0/31) | 55 (31/0) | 41.8 (31/0) | 52.5 (30/0) |

What the tiers produce:

- **Equations.** `flash` never produces LaTeX. `basic` produces token-spaced
  LaTeX such as `\int _ { D _ { \hat { p } } }`. `standard` and `advanced`
  produce compact LaTeX and keep `\tag{N}` equation numbers. `advanced` found a
  few more equation blocks at 2-3 times the cost of `standard`; whether they
  are real equations or split lines was not verified.
- **Tables.** `flash` gave pipe tables on digital PDFs but garbled math tables.
  `basic` and above returned tables with merged cells on the scan, and Markdown
  on digital PDFs.
- **OCR.** `auto` chose text extraction for the three digital articles and OCR
  for the book and the scan. `standard` with `ocr_mode = "ocr"` was identical
  to `auto` on the scan. `flash` with `ocr_mode = "txt"` returned an **empty
  document** for the scan, without an error; Laboro now fails such an
  attachment with a hint to use `auto`.

`standard` became the default: clean LaTeX and tables for about the cost of
`basic`, and 3-8 times slower than `flash` per page.

### Whole-library and container measurements

| Measurement | Result |
|---|---|
| `advanced` tier, parsing the 7 evaluation papers | 41 min |
| `flash` tier in the services pod (CPU), a 1-page PDF | 8.6 s |
| `standard` tier in the services pod | needs more than 2 GiB of memory in the Podman machine |

*Source: the maintainer's measurements, not yet part of a design record. The
memory need comes from the 1.2B vision-language model that `standard` and `advanced`
load through llama.cpp.*

## Retrieval

### Method

The retrieval numbers come from one query set:

- **48 hand-checked queries** over the **7 papers** of a test Zotero library
  (microscopy, metabolic modelling and robotics): 19 equation, 9 notation,
  8 figure, 5 table, 4 method and 3 concept queries;
- the questions are paraphrased rather than copied from the source text;
- every variant uses the `standard` tier, `qwen3-embedding:0.6b` through Ollama,
  the science query instruction (the default `query_prefix`), and a limit of
  20.

Each query names the item and the pages that answer it, in the
[query file format](indexing.md#index-eval) of `laboro index eval`. A query's
rank is the rank of the first hit from the right item and pages.

- **recall@k**: the share of queries answered within the first *k* hits.
- **MRR**: the mean of 1/rank, with a miss counting 0.
- **nDCG@10**: the mean of 1/log2(1 + rank) for ranks up to 10, with a miss
  counting 0 (since the retrieval profiles).

With 48 queries, **one query moves recall@k by 0.021**, so differences of one
or two queries are noise (see [how many queries a difference
needs](evaluation.md#how-many-queries-a-difference-needs)).

!!! note "The query set is private"

    The queries and the papers describe the maintainer's own library, so they
    are not in the repository. To check the defaults on your library, write a
    query file of your own questions and run `index eval`.

The queries were written by reading the target passages. They are paraphrased,
but still share domain terms with their passage, which favours lexical matching;
real questions asked before reading a paper share fewer.

### Retrieval profiles

*Source: `retrieval-profiles` design, D5 "Ablation ladder", 2026-12-18. One
index (`standard` tier, default chunking) holding every vector, one retrieval
profile per step, Qdrant 1.20.3, all profiles in one
`index eval --all-profiles` run. Latency is the mean and 95th percentile of
the whole search call on a laptop, query embedding included.*

| Step | Profile | recall@1 | recall@5 | recall@10 | recall@20 | MRR | nDCG@10 | Latency mean / p95 |
|---|---|---|---|---|---|---|---|---|
| 1 | chunk text, dense | 0.583 | 0.917 | 0.958 | 1.000 | 0.723 | 0.779 | 119 / 161 ms |
| 2 | chunk text, dense + BM25 (RRF) | 0.688 | 0.958 | 1.000 | 1.000 | 0.805 | 0.853 | 118 / 136 ms |
| 3 | title and headings context, dense | 0.646 | 0.896 | 0.917 | 0.979 | 0.762 | 0.797 | 111 / 128 ms |
| 3 | title and headings context, dense + BM25 | 0.688 | **0.979** | **1.000** | 1.000 | 0.816 | 0.862 | 120 / 136 ms |
| 4 | enrichment context (`context`, `gemma4:e2b`), dense | 0.646 | 0.917 | 0.938 | 0.979 | 0.751 | 0.795 | 119 / 186 ms |
| 4 | enrichment context, dense + BM25 | 0.667 | 0.979 | 1.000 | 1.000 | 0.800 | 0.850 | 119 / 138 ms |
| 5 | step 3 hybrid within the 3 best papers (`documents` stage) | 0.583 | 0.854 | 0.875 | 0.875 | 0.701 | 0.744 | 140 / 201 ms |
| 6 | step 2 hybrid, 50 candidates reranked | **0.812** | 0.938 | 0.979 | 1.000 | **0.876** | **0.901** | 7.7 / 9.3 s |
| 6 | step 4 hybrid, 50 candidates reranked | **0.812** | 0.938 | 0.979 | 1.000 | **0.876** | **0.901** | 7.7 / 9.3 s |

Step 5 also has a paper-level profile, `papers` (one dense vector of title and
abstract per item), scored on finding the right paper rather than the passage:
recall@1 0.583, recall@5 0.979, MRR 0.724, 108 ms. With only seven papers in
the index, everything but recall@1 is easy there.

The reranker was `bge-reranker-v2-m3` (Q4_K_M GGUF) served by
`llama-server --reranking` with one request at a time; it read the title,
headings and chunk text of each candidate.

- **Hybrid is the baseline to beat.** Adding BM25 to the plain chunk vector
  raised recall@1 from 0.583 to 0.688 and recall@10 to 1.000 at no latency
  cost, as in the earlier [hybrid search](#hybrid-search) evaluation.
- **Context lines help dense search** (recall@1 0.583 to 0.646, MRR 0.723 to
  0.762, the numbers of the earlier chunking evaluation) and are neutral to
  slightly positive within hybrid search, so the sample's `body` vector keeps
  title and headings.
- **Enrichment did not help** within noise, as before; it cost 124 minutes of
  local LLM time for these seven papers (served from the enrichment cache
  here).
- **The two-step `documents` stage hurt** with three papers: when the abstract
  points to the wrong paper, the right passage cannot be found at all
  (recall@20 0.875). It is meant for libraries with many papers and questions
  that name a topic; raise `candidates` before using it on a small library.
- **Reranking gave the largest gain in ranking:** recall@1 rose from 0.688 to
  0.812 and MRR from 0.805 to 0.876, at about 8 seconds per query with a local
  reranker. One equation query fell out of the top 10. Both reranked profiles
  ranked every query the same: the reranker's top hits were in both candidate
  sets.
- **Run-to-run variation:** rerunning step 3's hybrid profile moved one query
  by one rank (recall@1 0.667, MRR 0.805), which is the size of most
  differences above.

### Element points

*Source: `hierarchical-points` change (then `multimodal-vectors`), phase 1,
2026-12-19. One index (`standard` tier, default chunking) holding chunk and
element vectors of the 7 papers: 372 chunks, 57 equations, 57 figures and 12
tables. Every dense vector uses `qwen3-embedding:0.6b`, with title and
headings as context; element descriptions come from the phase 1 `elements`
enrichment target (now the `equations`, `figures` and `tables` targets) with
`gemma4:e2b` (126 requests, about 15 minutes on a laptop CPU).
Profiles were scored in one `index eval --all-profiles` run; latency is
39 ± 3 ms for all of them.*

An element hit counts when it is on one of the query's pages and the query's
`contains` text occurs in the chunk that holds the element, its content or its
description.

All 48 queries:

| Profile | recall@1 | recall@5 | recall@10 | MRR | nDCG@10 |
|---|---|---|---|---|---|
| chunks, dense + BM25 (baseline, step 3 above) | 0.667 | **0.979** | 0.979 | 0.805 | 0.848 |
| chunks, dense | 0.646 | 0.896 | 0.896 | 0.760 | 0.790 |
| chunks with element descriptions, dense + BM25 | **0.750** | **0.979** | **1.000** | **0.858** | **0.894** |
| chunks with element descriptions, dense | 0.583 | 0.896 | 0.958 | 0.739 | 0.793 |
| baseline + equation, figure and table vectors (RRF) | 0.688 | 0.958 | **1.000** | 0.809 | 0.856 |
| chunks with descriptions + element vectors (RRF) | 0.729 | 0.958 | **1.000** | 0.839 | 0.879 |

Element points alone, each on the queries of its kind, against the baseline
on the same queries:

| Queries | Profile | recall@1 | recall@5 | recall@10 | MRR | nDCG@10 |
|---|---|---|---|---|---|---|
| 19 equation | baseline | 0.632 | **0.947** | **0.947** | **0.761** | **0.804** |
| | equation points, LaTeX + description | **0.684** | 0.789 | 0.842 | 0.746 | 0.769 |
| | equation points, LaTeX only | 0.474 | 0.684 | 0.789 | 0.573 | 0.624 |
| 8 figure | baseline | 0.500 | **1.000** | **1.000** | 0.750 | 0.815 |
| | figure points, caption + description | **0.875** | **1.000** | **1.000** | **0.917** | **0.938** |
| | figure points, caption only | **0.875** | **1.000** | **1.000** | 0.906 | 0.929 |
| 5 table | baseline | 0.600 | **1.000** | **1.000** | 0.767 | 0.826 |
| | table points, table + description | **1.000** | **1.000** | **1.000** | **1.000** | **1.000** |
| | table points, table only | **1.000** | **1.000** | **1.000** | **1.000** | **1.000** |

- **Figure and table points answer figure and table questions best**, with
  their caption or table text alone: recall@1 rose from 0.500 to 0.875 on
  figure queries (3 of 8) and from 0.600 to 1.000 on table queries (2 of 5),
  with no enrichment. Few queries back this, and the model has to pick the
  profile, but such a profile costs one embedding per figure or table.
- **Equation points need descriptions and still do not beat chunks.** The
  LaTeX alone embeds poorly (MRR 0.573); with a description the equation
  points match the baseline at rank 1 but miss more in the top 10, since some
  equation questions are answered by the text around an equation.
- **Folding descriptions into chunks** gave the best hybrid numbers (recall@1
  0.750, MRR 0.858; 4 more queries at rank 1, 3 of them equation queries), but the same vector alone was slightly worse than the plain dense
  one (recall@1 0.583 against 0.646). It is not conclusive at this size, and
  costs one chat request per element, so it stays opt-in.
- **Fusing element vectors into the chunk profile did not help:** with RRF the
  element lists interleave with the chunk lists, and the hits move by about
  one query. RRF over the equation, figure and table vectors together ties the
  first hit of each list, so their order changes from run to run (recall@1
  between 0.17 and 0.31 over three runs); search one element kind per profile.
- **Run-to-run variation:** the baseline moved by one query at rank 1 over
  three runs (0.667 to 0.688), as before.

### Grouped element search

*Source: `hierarchical-points` change, phase 3, 2026-12-20. The papers and
queries of the element points above, re-indexed with equation runs (52 runs
where there were 57 single equations) and `index.chunk_id`. Element
descriptions as above. Element vectors: equations dense over description and
LaTeX with headings and the preceding sentence as context, plus BM25 over the
LaTeX; figures and tables dense over description and content. Each element
prefetch takes 20 candidates next to the baseline's two chunk prefetches of 50.
No rerank (see [Rerank](#rerank) for the same profiles reranked). Two runs.*

A profile with element prefetches now returns the chunk that holds a matched
element (see [Search](search.md#equations-figures-and-tables)), so a hit counts
as for chunks.

| Profile | recall@1 | recall@5 | recall@10 | recall@20 | MRR | nDCG@10 | latency (mean) |
|---|---|---|---|---|---|---|---|
| baseline (chunks, dense + BM25) | 0.646 / 0.667 | 0.979 | 0.979 | 1.000 | 0.794 / 0.805 | 0.840 / 0.848 | 39–42 ms |
| + equation prefetches | 0.646 / 0.625 | 0.979 | **1.000** | 1.000 | 0.790 / 0.778 | 0.843 / 0.834 | 50–52 ms |
| + figure and table prefetches | 0.646 / 0.667 | 0.958 | 0.979 | 1.000 | 0.787 / 0.795 | 0.834 / 0.840 | 49–51 ms |
| + all four | 0.583 / 0.646 | 0.958 | 0.979 | 1.000 | 0.756 / 0.784 | 0.811 / 0.832 | 57 ms |

Values are run 1 / run 2 where they differ.

- **No element prefetch beats the baseline.** Every difference is within the
  run-to-run variation, which moved the baseline itself by one query at rank 1.
- **Equation prefetches recover the hardest equation query** (rank 11 to 4)
  and bring equation recall@10 from 0.947 to 1.000, but move some rank-1 hits
  to rank 2.
- **Figure and table prefetches add nothing** on these queries: the baseline
  already finds every figure and table query in its top 10, and a group is
  scored by its best point, so an element first in its one list fuses to 0.5,
  below a chunk that both chunk lists rank high.
- **Scoring a group by the sum of its points** (tried once, not built) lifted
  table queries to recall@1 1.000 and figure queries to 0.625, but pushed
  notation queries down to 0.333 and the overall recall@1 to 0.583.
- Element prefetches stay commented out in the sample configuration until a
  larger query set (see [Evaluation](evaluation.md)) shows a difference.

### Rerank

*Source: `hierarchical-points` change, task 3.5, 2026-12-20. The index and
queries of the grouped element search above; Cohere Rerank 5 through
OpenRouter over 50 grouped candidates, reading title, headings, text and
element descriptions. Two runs; the reranked profiles ranked every query the
same in both.*

| Profile | recall@1 | recall@5 | recall@10 | MRR | nDCG@10 | latency (mean) | cost per query |
|---|---|---|---|---|---|---|---|
| baseline (chunks, dense + BM25) | 0.625 / 0.646 | 0.979 | 0.979 | 0.784 / 0.794 | 0.832 / 0.840 | 37 ms | – |
| + all four element prefetches | 0.625 / 0.604 | 0.958 | 0.979 | 0.778 / 0.768 | 0.828 / 0.820 | 41 ms | – |
| baseline, Rerank 5 Fast | 0.938 | **1.000** | **1.000** | 0.965 | 0.974 | 0.6–0.7 s | $0.0003 |
| baseline, Rerank 5 Pro | **0.979** | **1.000** | **1.000** | **0.990** | **0.992** | 0.8 s | $0.0008 |
| + element prefetches, Rerank 5 Pro | **0.979** | **1.000** | **1.000** | **0.990** | **0.992** | 0.8 s | $0.001 |

- **A hosted cross-encoder is the largest gain measured**: recall@1 from
  about 0.63 to 0.98, every query in the top 5, at under a second and a tenth
  of a cent per query. The local `bge-reranker-v2-m3` of the
  [retrieval profiles](#retrieval-profiles) reached 0.81 in about 8 seconds.
- **With rerank, element prefetches change nothing**: the passage is already
  among the 50 chunk candidates, and the reranker reads the element
  descriptions folded into its text.
- 47 of the 48 queries are at rank 1: the query set is too easy to tell
  reranked setups apart.

### Enrichment per target

*Source: `hierarchical-points` change, phase 4, 2026-12-20. The papers and
queries above, re-indexed with the four enrichment targets on
`deepseek-v4.1-flash` (Neuralwatt, `reasoning_effort = "none"`; figures
described from their images). Chunk vectors with title and headings, plus
`element_descriptions`, `enrichment` (the `context` note) or both, each in a
dense + BM25 profile. Two runs.*

| Chunk vector context (dense + BM25) | recall@1 | recall@5 | MRR | nDCG@10 |
|---|---|---|---|---|
| title, headings | 0.667 | 0.979 | 0.805 | 0.848 |
| + `enrichment` | 0.688 / 0.708 | 0.979 | 0.822 / 0.833 | 0.868 / 0.875 |
| + `element_descriptions` | 0.750 | 0.979 | 0.851 | 0.889 |
| + both | **0.771** | **1.000** | **0.870** | **0.903** |
| + both, with the four element prefetches | 0.688 / 0.729 | 0.938 | 0.814 / 0.835 | 0.860 / 0.876 |

- **Folding element descriptions into the chunk** is what helps, on equation,
  figure and table queries alike, without hurting the others; the context note
  adds about one query.
- **The model matters little**: these descriptions score like `gemma4:e2b`'s
  in the [element points](#element-points) measurement, and `glm-5.3-flash`'s
  figure descriptions like deepseek's. The hosted model enriched the eight
  papers in about two minutes for $0.074 (445 requests), where a laptop took
  hours.

### Figure image vectors

*Source: `hierarchical-points` change, phase 5, 2026-12-20. The index above
plus a figure image vector through `cohere/embed-5-fast` on OpenRouter (57
figures, 28.7K image tokens, $0.011). Two runs.*

| Profile | recall@1 | figure recall@1 | table recall@1 | MRR |
|---|---|---|---|---|
| chunks + element prefetches | 0.625 | 0.500 | 0.600 | 0.770 / 0.768 |
| + image prefetch, next to the figure text prefetch | 0.479 / 0.458 | 0.875 / 0.750 | 0.000 | 0.673 / 0.659 |
| image prefetch instead of the figure text prefetch | 0.604 / 0.625 | 0.500 | 0.600 | 0.765 / 0.775 |
| folded chunks | 0.729 / 0.771 | 0.500 / 0.625 | 0.800 | 0.850 / 0.870 |
| folded chunks + image prefetch | 0.750 / 0.792 | 0.500 / 0.750 | 0.800 | 0.858 / 0.879 |

- **Two prefetches of one figure point add up** in fusion and push figures
  above the passages every other question wants: tables fell to 0.
- **The image alone added nothing** here, where every figure has a caption and
  a description made from its image; reranked, every variant ranked alike. A
  query embedding through OpenRouter added about 200 ms per search.

### Chunking

*Source: `science-aware-chunking` design, D9 "Results", 2026-12-15. Dense
search (hybrid search did not exist yet).*

| Variant | Chunks | recall@1 | recall@5 | recall@10 | recall@20 | MRR |
|---|---|---|---|---|---|---|
| MVP chunker (baseline) | 287 | 0.583 | 0.938 | 0.958 | 1.000 | 0.731 |
| **Defaults** (target 1,600 / max 3,200, no enrichment) | 319 | **0.646** | 0.896 | 0.917 | 0.979 | **0.762** |
| Defaults + `references` in `embed_parts` | 319 | 0.625 | 0.917 | 0.938 | 0.979 | 0.751 |
| `target_chars` 1,000 / max 2,000 ¹ | 446 | 0.563 | 0.833 | 0.875 | 0.958 | 0.695 |
| `target_chars` 2,400 / max 4,000 ¹ | 296 | 0.604 | 0.875 | 0.896 | 0.958 | 0.718 |
| Defaults + enrichment `context` + `equations` (`gemma4:e2b`) | 319 | 0.563 | 0.917 | **0.958** | 0.958 | 0.726 |

¹ Indexed before tables and figures became floats. Compare them with the
defaults as they were then: recall@10 0.917, MRR 0.726. Both sizes are below
that.

Recall@10 of the defaults per kind of query:

| Kind | recall@10 |
|---|---|
| equation | 0.947 |
| notation | 0.889 |
| figure | 0.875 |
| table | 1.000 |
| method | 1.000 |
| concept | 0.667 |

- **The structure-aware chunker ranks the right passage higher.** recall@1 rose
  from 0.583 to 0.646 and MRR from 0.731 to 0.762. Eight queries improved their
  rank, six of them to rank 1, mostly equation queries that gained because the
  equation now shares a chunk with its introducing sentence and its "where …"
  definitions.
- **Some LaTeX-heavy queries got worse** under dense search: a 0.6B embedder
  gives little weight to an equation group made mostly of symbols. Hybrid
  search fixed these (below).
- **Embedding `references`** recovered one concept query but lowered recall@1
  and MRR, so it is off by default.
- **Chunk size:** 1,000 and 2,400 characters were both worse than 1,600 on
  every metric.

### Hybrid search

*Source: `hybrid-search` design, D8 "Results", 2026-12-15. One collection on
Qdrant 1.20.3.*

| Variant | recall@1 | recall@5 | recall@10 | recall@20 | MRR |
|---|---|---|---|---|---|
| `dense` | 0.646 | 0.896 | 0.917 | 0.979 | 0.762 |
| `keyword` | 0.708 | 0.917 | 0.979 | 0.979 | 0.802 |
| `keyword` without LaTeX stopwords | 0.667 | 0.917 | 0.979 | 0.979 | 0.780 |
| **`hybrid`, RRF, Qdrant's default k (the defaults)** | 0.667 | **0.979** | **1.000** | **1.000** | 0.802 |
| `hybrid`, RRF, `rrf_k = 60` | 0.646 | 0.938 | 0.979 | 1.000 | 0.773 |
| `hybrid`, DBSF | 0.688 | 0.958 | 1.000 | 1.000 | 0.805 |
| `hybrid`, `candidates = 20` | 0.667 | 0.979 | 1.000 | 1.000 | 0.802 |
| `hybrid`, `candidates = 100` | 0.688 | 0.979 | 1.000 | 1.000 | 0.812 |
| `hybrid` without LaTeX stopwords | 0.688 | 0.979 | 0.979 | 1.000 | 0.808 |

- `hybrid` reaches recall@10 of 1.000 for every kind of query; `dense` scores
  0.947 on equations, 0.889 on notation, 0.875 on figures and 0.667 on
  concepts.
- **Hybrid fixes the dense failures:** the notation query that dense search
  missed entirely moved to rank 3, a concept query from 12 to 2, equation
  queries from 7 to 2 and from 13 to 9, and a figure query from 19 to 3.
- **Ranking cost:** a few rank-1 hits moved to rank 2 or 3, but recall@5 rose
  from 0.896 to 0.979 and MRR from 0.762 to 0.802.
- **Keyword alone** has the best recall@1 but is brittle: it missed a
  paraphrase with no shared terms that hybrid keeps.
- **Fusion and candidates:** DBSF and `candidates = 100` differ from the
  defaults by one query's rank, which is noise. RRF with k = 60 is worse: with
  short candidate lists, a large k flattens the rank signal.
- **LaTeX stopwords** help keyword search (MRR 0.780 to 0.802) and are neutral
  for hybrid, so they stay.

### Enrichment

*Source: follow-up evaluation of enrichment variants (issue `ZoteroMCP-jel.13`,
recorded in the README on 2026-12-15).*

| Enrichment | recall@1 (hybrid) | recall@10 (hybrid) | MRR (hybrid) | MRR (dense) | Indexing time, 7 papers |
|---|---|---|---|---|---|
| none | 0.667 | 1.000 | 0.802 | 0.762 | – |
| `equations`, `gemma4:e2b` | 0.646 | 1.000 | 0.791 | 0.738 | 13 min |
| `equations`, `gemma4:latest` | 0.667 | 1.000 | 0.798 | 0.758 | 23 min |
| `context`, `gemma4:e2b` | 0.688 | 1.000 | 0.810 | 0.751 | 124 min |

All differences are within one query, so enrichment stays off by default.
These are the former chunk-level targets; element descriptions folded into the
chunk did help (see [Enrichment per target](#enrichment-per-target)). In
the earlier chunking evaluation, `context` plus `equations` with `gemma4:e2b`
cost about 25 s per request on a laptop (158 chunks took 65 minutes). It
recovered hard equation queries under dense search but moved seven rank-1 hits
to rank 2, most likely because neighbouring chunks of one section get
near-identical `context` sentences.

### `advanced` versus `standard`

*Source: the maintainer's evaluation on 2026-12-15, dense search on the same
7 papers and 48 queries, default chunking (results not yet part of a design
record).*

| Tier | recall@1 | recall@5 | recall@10 | recall@20 | MRR | Extraction time, 7 papers |
|---|---|---|---|---|---|---|
| `standard` (default) | **0.646** | 0.896 | 0.917 | **0.979** | **0.762** | – |
| `advanced` | 0.604 | 0.896 | **0.938** | 0.958 | 0.735 | 41 min |

`advanced` found more display equations (58 against 50) but did not retrieve
better: with 48 queries one query moves recall by 0.021, and of the 12
queries whose rank changed, 10 moved by one or two places either way. One
concept query rose into the top 10 and one figure query fell out of the top
20. `standard` stays the default.
