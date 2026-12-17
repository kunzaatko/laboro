---
icon: lucide/gauge
---

# Benchmarks

These measurements chose Laboro's defaults. They come from the design records
of the OpenSpec changes in
[`openspec/changes/archive/`](https://github.com/kunzaatko/laboro/tree/trunk/openspec/changes/archive),
and each table names its source. They are small, single-machine measurements:
read them as evidence for the defaults, not as guarantees for your library, and
measure your own with [`index eval`](indexing.md#index-eval).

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

With 48 queries, **one query moves recall@k by 0.021**, so differences of one
or two queries are noise.

!!! note "The query set is private"

    The queries and the papers describe the maintainer's own library, so they
    are not in the repository. To check the defaults on your library, write a
    query file of your own questions and run `index eval`.

The queries were written by reading the target passages. They are paraphrased,
but still share domain terms with their passage, which favours lexical matching;
real questions asked before reading a paper share fewer.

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

All differences are within one query, so enrichment stays off by default. In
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
