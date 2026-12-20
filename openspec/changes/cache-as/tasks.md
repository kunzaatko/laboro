## 1. cache_as

- [x] 1.1 Parse `model` as an ID or `{ id, cache_as }` on models, embeddings and rerankers; reject a reranker's `cache_as`
- [x] 1.2 Identify the model by `cache_as` or its ID alone in the enrichment cache key and fingerprint and in the embedding endpoint identity; drop base URL and adapter
- [x] 1.3 Adopt entries under the old keys on first use
- [x] 1.4 Drop `mtime` from the attachment fingerprint
- [x] 1.5 Tests: endpoints at different providers share keys, fingerprints and vector definitions; legacy entries are adopted; the table form and its errors
- [x] 1.6 Document it
