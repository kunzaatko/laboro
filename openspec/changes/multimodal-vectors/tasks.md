## 1. Phase 1: element points (text)

- [x] 1.1 Element extraction from chunk units; element payload; IDs.
- [x] 1.2 Enrichment target `elements` (per-element descriptions, cached).
- [x] 1.3 Element vectors and hits; query kinds `equation`, `figure` in the eval file; measure.

## 2. Phase 2: image vectors

- [x] 2.1 Verify the adapter table (D3) against current provider APIs.
- [ ] 2.2 Adapters with image input (`vllm`, `jina`, `voyage`, `cohere`) and the reranker's response shapes (D3); capability validation.
- [ ] 2.3 Figure and table image vectors; measure on figure queries.

## 3. Phase 3: multivector rescoring

- [ ] 3.1 Multivector params (MaxSim, `m = 0`); cache format for multivectors.
- [ ] 3.2 `rescore` stage; ColBERT over chunks; measure.

## 4. Phase 4: page points

- [x] 4.1 Page text points.
- [ ] 4.2 Decide page rendering (D5) and, if chosen, page image or ColPali vectors; measure.

## 5. Each phase

- [ ] 5.1 Docs (configuration adapters with the privacy note, benchmarks), `just format`, clippy, `just test`, `openspec validate --strict`.
