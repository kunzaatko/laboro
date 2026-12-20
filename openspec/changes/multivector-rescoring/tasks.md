## 1. Multivector rescoring (deferred)

- [ ] 1.1 Multivector params (MaxSim, `m = 0`); cache format for multivectors.
- [ ] 1.2 Adapters with multivector output (`vllm` `/pooling` `token_embed`, `jina` `return_multivector`); capability validation.
- [ ] 1.3 `rescore` stage; ColBERT over chunks; measure.

## 2. Learned sparse vectors (deferred)

- [ ] 2.1 `type = "sparse"` through `tei` `/embed_sparse`; measure against `bm25`.

## 3. Each phase

- [ ] 3.1 Docs (configuration adapters with the privacy note and storage estimate, benchmarks), `just format`, clippy, `just test`, `openspec validate --strict`.
