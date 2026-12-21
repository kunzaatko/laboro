## Why

The provider (base URL) and the model name key the enrichment and embedding caches and the fingerprints. Moving a model to another host, switching to another name of the same model such as a cheaper `:flex` tier, or replacing a model whose outputs should be kept requests every output and re-indexes every attachment again. The PDF's `mtime` in the fingerprint re-indexes a PDF that was only touched.

## What Changes

- `model` in `[models.NAME]`, `[embeddings.NAME]` and `[rerankers.NAME]` takes either an ID or `{ id = "ID", cache_as = "NAME" }`.
- Caches and fingerprints identify a model by its `cache_as` name, else its ID (embeddings: and their dimensions). The base URL and the embedding adapter are no longer inputs. Requests, usage records and prices still use the ID.
- Entries under the old keys (with the base URL) are adopted on first use: moved to the new key, not requested again.
- The attachment fingerprint no longer includes the PDF's `mtime`; its `md5` covers the content.
- Rerank results are not cached, so a reranker's `cache_as` is rejected.

## Impact

- `src/config/{grammar,mod,profiles}.rs`, `src/semantic/{enrich,embedding,embedding_cache,index,sync}.rs`, `docs/configuration.md`.
- Specs: `semantic-point-payload` (enrichment cache key), `semantic-index-sync` (fingerprint, embedding cache key).
- Every fingerprint changes once: the next sync re-indexes everything from the caches, without model requests.
