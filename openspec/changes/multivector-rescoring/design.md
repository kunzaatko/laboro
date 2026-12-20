## Context

Split from the former `multimodal-vectors` change, where multivector rescoring was phase 3. Deferred: nothing here is built.

## Decisions

### D1. Multivectors only rescore (former D4)

Multivectors are large: one vector per token or image patch, so a ColPali page is about 1,000 vectors of 128 dimensions.
- **Storage:** they get `MaxSim` comparison and `hnsw_config.m = 0`, so no graph is built.
- **Querying:** a profile uses one in `rescore = { vector, candidates }`. The prefetch stages produce candidates, and the multivector orders them. Qdrant's Query API does this in the same request.
- **Disk:** the embedding cache stores multivectors too, so a rebuild sends nothing. The size estimate goes in the docs.

### D2. Qdrant parameters

A multivector is a named dense vector with `multivector_config = { comparator = max_sim }` and `hnsw_config.m = 0`. The query sends the query's multivector to the rescoring stage over the prefetches; Qdrant never searches the multivector without candidates.

### D3. Adapters

Checked against each provider's API reference on 2026-12-19 (the adapter check of the former `multimodal-vectors` change; the image and rerank columns are in `hierarchical-points`):

| Adapter | Multivector | Sparse |
|---|---|---|
| `openai` | no | no |
| `vllm` | `POST /pooling`, `task = "token_embed"` (ColBERT, ColPali, ColQwen) | no (BGE-M3 token weights need the tokenizer) |
| `jina` | `return_multivector` (v4: text and images; colbert-v2: text) | no |
| `voyage` | no | no |
| `cohere` | no | no |
| `tei` | no | `/embed_sparse` (SPLADE) |

- **Query side:** multivector models embed the text query with the same model and endpoint; only the query flag differs (`task` for Jina, the checkpoint's own prompt for vLLM).
- **Validation:** a `multivector` or `sparse` vector on an adapter without that capability fails at load, naming both.

### D4. Storage and the pooled first stage

At float32, a ColPali-style page is 700–1,030 vectors of 128 dimensions, 360–530 KB per page. Qdrant's PDF tutorial keeps a mean-pooled version (about 32 vectors per page) for the first stage and the full multivector with `m = 0` for rescoring only. Laboro follows the same pattern if page multivectors are added: a pooled or single-vector prefetch, the full multivector in `rescore`.

## Risks

- **Storage:** multivector storage dominates every other vector; the docs give the estimate per page and per chunk.
- **Provider drift:** provider APIs change, and adapters are small and tested with httpmock plus one live smoke test each.
