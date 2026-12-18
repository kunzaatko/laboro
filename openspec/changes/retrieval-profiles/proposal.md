## Why

With several indexes and vectors (`embedding-profiles`), how to query them becomes the next experiment:
- which vectors to prefetch, and how many candidates each;
- RRF or DBSF fusion;
- whether a cross-encoder reranker on the fused candidates beats adding vectors (research suggests it usually does);
- whether paper-level hits should narrow the chunk search.

Today these are a handful of `[search]` keys, so each comparison means editing the configuration between eval runs.

Different questions also need different retrieval:
- "which papers are about X" wants one hit per paper from title and abstract;
- "where is the loss for Y defined" wants equation-heavy chunks with exact symbols;
- a general question wants hybrid with reranking.

The model is in the best position to choose per task, if the options are described to it.

## What Changes

- **BREAKING: retrieval profiles.** `[retrieval.NAME]` replaces `[search]`, and `[retrieval].default` names the default profile. A profile names an index and:
  - its prefetch branches (vector, candidates, optional level);
  - its fusion (`rrf`, with optional `rrf_k`, or `dbsf`);
  - an optional rerank stage;
  - optional grouping to one hit per item;
  - an optional two-step "papers first" stage: document hits restrict the chunk search to their items;
  - a `description` written for the model.
- **Rerankers.** `[rerankers.NAME]` describes a reranking endpoint with an `api` adapter. This change ships `cohere`, the `/rerank` request shape that vLLM, llama.cpp, Infinity, Jina, Cohere and Voyage accept.
- **The model chooses the profile.**
  - `zotero_semantic_search` takes `profile` (the configured names) instead of `mode`.
  - The server instructions list every profile with its description.
  - A generated resource, `laboro://docs/semantic/retrieval-profiles`, explains what each profile embeds, how it ranks and what it costs.
- **Benchmarks across profiles.**
  - `index eval` takes `--profile` repeatedly, or `--all-profiles`. It reports each profile side by side: recall@1/5/10/20, MRR, nDCG@10, recall@10 per query kind, and mean query latency.
  - Document-level hits match a query by item.
  - The JSON output is stable, so results can be collected into the docs' benchmarks page.
- **Ad-hoc search from the CLI.** `laboro index search QUERY --profile NAME` prints the hits for manual inspection.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: `[retrieval.*]` and `[rerankers.*]` replace `[search]`; the namespace list.
- `semantic-search`: profile-driven retrieval and the tool's `profile` input.
- `semantic-index-sync`: eval compares profiles; `index search`.
- `mcp-resources`: the retrieval-profiles resource and instructions.

## Impact

- `src/config/`, `src/semantic/search.rs` (profile execution: prefetch tree, fusion, groups, two-step), new rerank client, `src/semantic/eval.rs`, `src/delivery/mcp/` (tool input, instructions, resource), `src/delivery/cli.rs` (`index search`, eval flags), docs (search, benchmarks).
- Built on `embedding-profiles`; implemented on the same branch. `metadata-translation` and `item-list` are archived first, because this change rewrites the namespace list they extend.
