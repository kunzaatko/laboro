## 1. cache_as

- [x] 1.1 Parse `model` as an ID or `{ id, cache_as }` on models, embeddings and rerankers; reject a reranker's `cache_as`
- [x] 1.2 With `cache_as`, identify the model by that name alone in the enrichment cache key and fingerprint and in the embedding endpoint identity
- [x] 1.3 Tests: endpoints at different providers with one `cache_as` share keys, fingerprints and vector definitions; the table form and its errors
- [x] 1.4 Document it
