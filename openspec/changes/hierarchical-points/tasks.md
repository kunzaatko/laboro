## 1. Phase 1: element points (text)

- [x] 1.1 Element extraction from chunk units; element payload; IDs.
- [x] 1.2 Enrichment target `elements` (per-element descriptions, cached).
- [x] 1.3 Element vectors and hits; query kinds `equation`, `figure` in the eval file; measure.

## 2. Phase 2: figure image vectors

- [x] 2.1 Verify the adapter table (D3) against current provider APIs.
- [ ] 2.2 Adapters with image input (`vllm`, `jina`, `voyage`, `cohere`) and the reranker's response shapes (D3); capability validation.
- [ ] 2.3 Figure image vectors; measure on figure queries.

## 3. Hierarchy

- [ ] 3.1 Settle the design with the user: parent-chunk grouping, shared prefetch, equation treatment and configuration grammar; then add its tasks.

## 4. Each phase

- [ ] 4.1 Docs (configuration adapters with the privacy note, benchmarks), `just format`, clippy, `just test`, `openspec validate --strict`.
