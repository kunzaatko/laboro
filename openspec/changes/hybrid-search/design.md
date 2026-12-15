## Context

Search embeds the query and asks Qdrant for the nearest `dense` vectors (`semantic::search::Searcher`, `QdrantStore::search`). The science-aware-chunking eval measured these misses over 48 queries on the MCP Test library:
- a notation query (q9) outside the top 20;
- LaTeX-heavy equation groups (q24, q26) below rank 5;
- recall@10 for notation at 0.889.

Hybrid dense plus lexical retrieval is the standard fix for exact terms and symbols. The research table of science-aware-chunking already pointed to it, and `ZoteroMCP-jel.2` deferred it to this change.

## Evidence

Probed on 2026-12-15 against a self-hosted Qdrant, via REST:

| Probe | 1.19.0 | 1.20.3 |
|---|---|---|
| Sparse vector filled by server-side inference (`Document{text, model: "qdrant/bm25"}`) | works | not tried |
| Adding a sparse vector to an existing collection (`PATCH sparse_vectors`) | rejected: "Not existing vector name" | not tried |
| Full-text index with `scoring: {type: bm25}` | accepted, but scoring is ignored | works |
| `{"query": {"text": …}, "using": "chunk.text"}` | rejected: format error | BM25 scores |
| The same index added after points exist | not tried | works, no re-upload |
| Re-declaring an unscored text index with scoring | not tried | works in place |
| `prefetch` of text and dense with `{"rrf": {}}` | not tried | works |
| The text query against `g_{ij}` and `alpha` | not tried | matches `g_{ij}` and `\alpha_i` |
| Custom stopwords (`{"languages": ["english"], "custom": […]}`) | not tried | works |
| A text query on an unscored index | not tried | "The text index on `chunk.text` does not score: set `scoring` on it" |

Qdrant's documentation recommends BM25 on a full-text index over BM25 sparse vectors. The text-index path computes the average document length from the data and needs no embeddings ([sparse vector search](https://qdrant.tech/documentation/search/text-search/sparse-vector-search/), [hybrid queries](https://qdrant.tech/documentation/search/hybrid-queries/)). RRF takes a `k` from 1.16.

## Goals / Non-Goals

**Goals:**
- Lexical matching of symbols and exact terms, fused with dense retrieval.
- No re-indexing for existing users.
- One configurable default, chosen by `index eval`.

**Non-Goals:**
- Learned sparse models such as SPLADE or BM42.
- Reranking. MIRB shows rerankers hurt on math.
- Lexical search over enrichment text, titles or headings. Only `chunk.text` is indexed.
- Supporting keyword search on Qdrant older than 1.20.

## Decisions

### D1. BM25 runs on a full-text payload index, not a sparse vector

**What.** `chunk.text` gets a text index with:
- `tokenizer: word` and `lowercase: true`;
- `stopwords: {languages: [<keyword_language>], custom: <keyword_stopwords>}`;
- `stemmer: snowball(<keyword_language>)`;
- `scoring: bm25`.

With `keyword_language = "none"`, both the stemmer and the language stopwords are left out.

**Why.** A sparse vector cannot be added to an existing collection, so every user would have to run `index rebuild`, and the fingerprint would need to cover it. A text index is collection metadata: it is created or changed in place and leaves points untouched. Qdrant also recommends it.

**Alternative considered.** A client-side BM25 tokenizer in Rust was rejected: it duplicates what Qdrant does, and it would need a stemmer crate.

### D2. Index parameters are reconciled, not only created

`PAYLOAD_INDEXES` keeps the field list. `ensure_collection` reads `payload_schema` and handles each field as follows:
- a missing index is created;
- a text index whose parameters differ from the desired ones is re-declared with the desired parameters.

Parameters differ, for example, after a stopword change, or when an index was created on Qdrant 1.19, which accepts `scoring` but drops it. Re-declaring rebuilds the index on the server and leaves points untouched. Other index kinds keep today's rule: existing means done.

### D3. Search modes

| Mode | Query |
|---|---|
| `dense` | today's nearest search on `dense` |
| `keyword` | `Query::new_text(query)` using `chunk.text` |
| `hybrid` | two prefetches, dense and text, each with limit `max(candidates, limit)` and the filter, then fusion with `limit` |

The filter is set on each prefetch and on the top-level query, so filtered results are correct whatever the server does with filters on fused queries. The query prefix (the Qwen3 instruction) is used only for the dense embedding; the text query gets the raw query.

### D4. Fusion

`fusion` is one of:
- `rrf` (default), with optional `rrf_k`. When unset, Qdrant's default k applies.
- `dbsf`.

RRF depends only on ranks, so it needs no score calibration between cosine and BM25.

### D5. `score` depends on the mode

`score` is:
- the cosine similarity in `dense` mode;
- the BM25 score in `keyword` mode;
- the fused score in `hybrid` mode.

The tool description and the hit schema say that scores compare only within one response.

### D6. Server version check

Keyword and hybrid search need Qdrant 1.20. The searcher reads the server version once, through the health check, before the first keyword or hybrid query. If the version is older, the query fails with:

> keyword and hybrid search need Qdrant 1.20 or newer (server is X); set `[search].mode = "dense"` or upgrade

If the index is missing or does not score, because the collection has not been synced since the upgrade, Qdrant's own message is wrapped with the hint to run `zotero-mcp index sync`. Sync still creates the index on older servers, where it works as an unscored text index, and the first sync after an upgrade re-declares it with scoring.

### D7. Configuration

```toml
[search]
mode = "hybrid"              # dense | hybrid | keyword
fusion = "rrf"               # rrf | dbsf
# rrf_k = 60                 # optional; Qdrant's default when unset
candidates = 50              # per-branch candidates before fusion, at least the limit
keyword_language = "english" # BM25 stemming and stopwords; "none" disables both
keyword_stopwords = [...]    # extra stopwords; default: LaTeX markup commands
```

Validation:
- `candidates` is 1 to 1,000;
- `rrf_k` is 1 or more;
- `rrf_k` together with `fusion = "dbsf"` is an error;
- `keyword_language` is a non-empty string;
- the stopwords are non-empty, lowercase, single tokens.

**Default `keyword_stopwords`.** These are LaTeX commands that format but do not name anything:

`mathbf, mathrm, mathit, mathcal, mathbb, mathsf, mathtt, mathfrak, boldsymbol, bm, operatorname, text, textrm, textbf, textit, left, right, big, bigl, bigr, bigg, biggl, biggr, begin, end, array, aligned, cases, matrix, pmatrix, bmatrix, quad, qquad, displaystyle, tag, nonumber, label, hspace, vspace, limits`

Math operators such as `frac`, `sum`, `partial` and `sqrt` are kept.

**Default `mode`.** The eval below decides it. `hybrid` becomes the default only if it improves recall@10 or MRR over `dense` on the query set; otherwise the default stays `dense`.

### D8. Evaluation

`index eval --mode M` overrides the configured mode, so one collection serves every mode. The eval runs on the MCP Test library with the shipped defaults and the 48-query set, on Qdrant 1.20.3. It compares:
- `dense`;
- `keyword`;
- `hybrid` with RRF;
- `hybrid` with DBSF;
- `hybrid` without the LaTeX stopwords;
- `hybrid` with `candidates` 20 and 100.

The results table and the chosen defaults go into this design.

**Results.**

Setup:
- 48 hand-checked queries over the 7 papers;
- `standard` tier, `qwen3-embedding:0.6b`, the science query instruction;
- one collection on Qdrant 1.20.3;
- limit 20.

| Variant | recall@1 | recall@5 | recall@10 | recall@20 | MRR |
|---|---|---|---|---|---|
| `dense` (previous behaviour) | 0.646 | 0.896 | 0.917 | 0.979 | 0.762 |
| `keyword` | 0.708 | 0.917 | 0.979 | 0.979 | 0.802 |
| `keyword` without LaTeX stopwords | 0.667 | 0.917 | 0.979 | 0.979 | 0.780 |
| **`hybrid`, RRF, Qdrant's default k (the defaults)** | 0.667 | **0.979** | **1.000** | **1.000** | 0.802 |
| `hybrid`, RRF, `rrf_k = 60` | 0.646 | 0.938 | 0.979 | 1.000 | 0.773 |
| `hybrid`, DBSF | 0.688 | 0.958 | 1.000 | 1.000 | 0.805 |
| `hybrid`, `candidates = 20` | 0.667 | 0.979 | 1.000 | 1.000 | 0.802 |
| `hybrid`, `candidates = 100` | 0.688 | 0.979 | 1.000 | 1.000 | 0.812 |
| `hybrid` without LaTeX stopwords | 0.688 | 0.979 | 0.979 | 1.000 | 0.808 |

Per kind:
- `hybrid` reaches recall@10 of 1.000 for every kind.
- `dense` scores 0.947 on equations, 0.889 on notation, 0.875 on figures and 0.667 on concepts.

Reading:
- **Hybrid fixes the known dense failures.**
  - Notation q9 moves from a miss to rank 3.
  - Concept q19 moves from 12 to 2.
  - Equation q26 moves from 7 to 2, and q24 from 13 to 9.
  - Figure q42 moves from 19 to 3.
- **Ranking cost.** A few rank-1 hits move to rank 2 or 3 (q45, q48). recall@5 rises from 0.896 to 0.979, and MRR from 0.762 to 0.802.
- **Keyword alone** has the best recall@1. It is brittle, though: it misses q45, a paraphrase with no shared terms, and ranks q48 eighth. Hybrid keeps both.
- **Fusion and candidates.** DBSF and `candidates = 100` differ from the defaults by one query's rank, which is within noise for 48 queries. RRF with k = 60 is worse: with short candidate lists, a large k flattens the rank signal.
- **LaTeX stopwords.** They help keyword search (MRR 0.780 → 0.802) and are neutral for hybrid, so they stay.
- **Re-declaring the index.** Changing `keyword_stopwords` re-declared the index on the live collection while sync reported all 7 attachments unchanged. This confirms D2.

**Defaults:**
- `mode = "hybrid"`;
- `fusion = "rrf"`, with `rrf_k` unset;
- `candidates = 50`;
- `keyword_language = "english"`;
- the LaTeX `keyword_stopwords`.

Caveat: the queries were written by reading the target passages. They are paraphrased, but they still share domain terms with their passage, which favours lexical matching. Real questions asked before reading a paper share fewer terms. Hybrid stays the safer default, because it never fell below dense on any kind.

## Risks / Trade-offs

- **Older Qdrant servers.** Users on a server older than 1.20 who keep the default `hybrid` get an error until they upgrade or set `dense`. The error says exactly that, and the README states the version.
- **LaTeX tokens.** The word tokenizer splits LaTeX into command names and single letters. Single-letter tokens such as `x` or `k` are frequent and get a low IDF, so they cost little. The stopword list removes the markup words.
- **Index size.** A text index over `chunk.text` roughly doubles the payload index memory for large libraries. This is acceptable: the text is already stored in the payload.
- **Score semantics.** Callers that compared `score` across queries or modes now get mode-dependent values. The tool documentation says so.
