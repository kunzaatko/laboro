## Configuration shape

```toml
[rerankers.bge]
api = "cohere"                          # POST {base_url}/rerank {model, query, documents, top_n}
base_url = "http://gpu-box:8000/v1"
model = "BAAI/bge-reranker-v2-m3"
concurrency = 4
# api_key_env = "RERANK_API_KEY"

[retrieval]
default = "hybrid"

[retrieval.hybrid]
description = "General questions about the content of papers: concepts, methods, results."
index = "main"
fusion = "rrf"
prefetch = [
  { vector = "body", candidates = 50 },
  { vector = "keywords", candidates = 50 },
]
rerank = { reranker = "bge", candidates = 50, text = ["title", "headings", "text"] }

[retrieval.papers]
description = "Which papers are about a topic: one hit per paper, from title, abstract and tags."
index = "main"
prefetch = [{ vector = "paper", candidates = 50 }]

[retrieval.in-papers]
description = "Passages, but only from the papers most about the topic; for questions that name a field or problem."
index = "main"
documents = { vector = "paper", candidates = 10 }   # step 1: items; step 2: chunks of those items
prefetch = [{ vector = "body", candidates = 50 }, { vector = "keywords", candidates = 50 }]

[retrieval.notation]
description = "Exact symbols, acronyms and equation names: keyword first."
index = "main"
prefetch = [{ vector = "keywords", candidates = 100 }]
```

## Decisions

### D1. One query per profile through the Query API

A profile compiles to one Qdrant query:
- **prefetch branches:** one per entry; the dense branches embed the query with their endpoint's `query_prefix`, and `bm25` branches send the raw text;
- **fusion:** when there are several branches;
- **result:** `limit` from the caller, or groups by `zotero.parent_item.key` when `group_by_item = true`.

Filters apply to every branch, as today. A branch's `level` adds an `index.level` condition and defaults to its vector's level.

The two-step `documents` stage runs a first query on the document vector and adds the returned item keys as a `should`/`must` condition to the second. Qdrant has no join, so this is two round trips.

### D2. Rerank after fusion, outside Qdrant

The fused top `candidates` are sent to the reranker with the query.
- **What the reranker sees:** `text` chooses what is joined per candidate. The default is title, headings and chunk text.
- **Result order:** the reranker's order replaces the fused order, and `score` becomes the reranker's score.
- **Failure:** a reranker failure fails the search; there is no silent fallback to the fused order, since that would corrupt eval numbers.

Calls go through the same per-endpoint limiter as embeddings.

### D3. Profiles are described to the model, not inferred

The model chooses by name. Its information comes from two places:
- **Server instructions:** one line per profile (`name: description`).
- **The resource:** `laboro://docs/semantic/retrieval-profiles` lists, per profile:
  - the index;
  - the vectors with their composition (level, blocks, context, fields, model);
  - fusion, rerank and grouping;
  - which hit fields are present (document hits have no pages or text but carry the abstract);
  - a cost note: every dense branch embeds the query once, a rerank adds a round trip, and the two-step stage adds a query.

Writing a good `description` is the user's lever. `config init` ships descriptions for its default profiles.

### D4. Eval compares profiles in one run

`index eval --queries FILE --profile a --profile b` (or `--all-profiles`) runs every query through each profile.

The report has, per profile:
- recall@1/5/10/20, MRR and nDCG@10, with binary relevance;
- recall@10 per `kind`;
- mean and p95 latency.

The table puts the profiles in columns; `--json` emits `{profile: report}`.

Hit matching:
- a chunk hit matches as today (item or attachment, pages, `contains`);
- a document hit matches on the item alone, so a "papers" profile can be scored on known-paper queries.

### D5. Ablation ladder for the benchmarks page

The research input orders the experiments. Each step is a profile or index added next to the previous ones, scored on the same query file:
1. `body` dense only;
2. `body` with `keywords` (hybrid RRF);
3. context lines (title, headings) in `body`;
4. LLM enrichment context;
5. document level (`papers`, `in-papers`);
6. rerank on the step-2 or step-4 profile;
7. equation and figure points and images (`multimodal-vectors`).

The docs' benchmarks page gets a table per step.

## Risks

- **Choice quality:** a model may pick poorly. Every profile still returns hits, and the default is the best-scoring general profile.
- **Reranker latency:** about 50 candidates per query, which is fine locally and on a GPU box, but slow on CPU.
- **Small query sets:** with 48 queries one query moves recall by 0.02, so the comparison is only as good as the query set. The docs say how to grow it: 50–100 queries across known-paper, concept, equation, figure and cross-paper kinds.
