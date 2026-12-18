## 0. Order

- [x] 0.1 Archive `metadata-translation` and `item-list` (this change rewrites the namespace list), then implement on the `embedding-profiles` branch.

## 1. Configuration

- [x] 1.1 `[retrieval]`, `[retrieval.*]`, `[rerankers.*]`; validation across indexes and vectors; `config init` ships `hybrid`, `papers` and `notation` profiles with descriptions.

## 2. Search

- [x] 2.1 Profile compilation to one Query API request (prefetch per vector, level conditions, fusion, groups); unit tests on the built request.
- [x] 2.2 Two-step `documents` stage.
- [x] 2.3 Rerank client (`cohere` shape) with the shared per-endpoint limiter; httpmock tests; live test against one provider.
- [x] 2.4 Document hits; `score` semantics per last stage.

## 3. MCP

- [x] 3.1 `profile` input (enum from configuration) replaces `mode`; instructions list profiles.
- [x] 3.2 `laboro://docs/semantic/retrieval-profiles` generated from the configuration.

## 4. Eval and CLI

- [x] 4.1 `index eval --profile/--all-profiles`, nDCG@10, latency, side-by-side table and JSON.
- [x] 4.2 `index search`.
- [x] 4.3 Benchmarks page: ablation ladder on the test library's 48 queries (steps 1–6 of the design).

## 5. Verification

- [x] 5.1 `just format`, clippy, `just test`, `openspec validate --strict`.
