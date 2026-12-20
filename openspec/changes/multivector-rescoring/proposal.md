**Status: deferred.** Split from the former `multimodal-vectors` change. It waits until the main chunk profile and `hierarchical-points` are tuned and measured, and is picked up when a measurement asks for a rescoring stage.

## Why

A single vector per chunk or page compresses away the token-level evidence that late-interaction models keep. ColBERT-style text multivectors score exact terms and symbols token by token, and ColPali-style page-image multivectors retrieve tables, diagrams and layouts without OCR. Both order candidates by MaxSim over one vector per token or image patch, which makes them strong rerankers and expensive indexes: a page is about a thousand vectors.

So multivectors belong behind the profile and eval machinery as a rescoring stage over candidates the existing prefetches produce, never as a first-stage search.

Assumption, from the user: any model reachable over an API through some provider is available. So the gap is adapters per API family, not model availability.

## What Changes

- **Multivectors.** `type = "multivector"` covers ColBERT-style text and ColPali-style page images. They are stored with MaxSim and no HNSW graph.
- **Rescore stage.** A profile may declare `rescore = { vector, candidates }`; the prefetched candidates are ordered by MaxSim against the query's multivector in the same Qdrant query.
- **Adapters.** `vllm` (`POST /pooling`, `task = "token_embed"`) and `jina` (`return_multivector`) serve multivectors; adapter capabilities (`hierarchical-points`) gain the multivector input.
- **Embedding cache.** The cache stores multivectors too, so a rebuild sends nothing.
- **Learned sparse vectors.** `type = "sparse"` comes from an endpoint (SPLADE through `tei`'s `/embed_sparse`), alongside `bm25`. Also deferred; kept here because it shares the adapter work and the "vector types beyond dense" configuration.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: vector types `multivector` and `sparse`.
- `semantic-search`: rescoring with multivectors.

## Impact

- `src/semantic/qdrant.rs` (multivector and sparse vector params), `src/semantic/embedding.rs` and the embedding cache (multivector responses and storage), `src/semantic/search.rs` (the rescore stage), the configuration grammar, eval.
- **Storage** dominates: see the design's numbers before enabling page multivectors.
- **Privacy:** hosted providers receive the text, and for ColPali the page images, of the user's papers. The configuration docs say so next to the adapters.
- Builds on `hierarchical-points` (adapter capabilities). Page multivectors also need `page-points` (page rendering).
