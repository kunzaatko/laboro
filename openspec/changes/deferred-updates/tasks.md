## 1. Deferral

- [x] 1.1 `--update` on `index sync`; classify outdated (attachment, index) pairs as cache-only without it
- [x] 1.2 Cache-only enrichment and embedding: a miss returns a deferral before any request
- [x] 1.3 Skip extraction for cache-only attachments without a cached MinerU result
- [x] 1.4 Deferred outcome: keep points, refresh changed parent metadata, count `deferred`, report the follow-up

## 2. Embedding space

- [x] 2.1 `index.space` on attachment points; bump `PAYLOAD_VERSION`; read it with the indexed state
- [x] 2.2 Refuse an index whose space changed without `--update`

## 3. Docs and tests

- [x] 3.1 Tests: deferral on a miss, re-index on hits, `--update`, space refusal
- [x] 3.2 Document `--update` and deferral
