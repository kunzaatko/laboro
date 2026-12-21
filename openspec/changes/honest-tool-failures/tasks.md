## 1. Retries

- [x] 1.1 Share the retry policy and jittered delay between the Zotero client and the model clients
- [x] 1.2 Embedding, rerank and enrichment retry 429, 5xx and transport errors with backoff and `Retry-After`

## 2. Honest failures

- [x] 2.1 Known tools fail with `isError` results
- [x] 2.2 Rate-limited and unavailable searches say what failed and who can fix it
- [x] 2.3 A missing API key variable blocks only the profiles that need it; the instructions name it
- [x] 2.4 Tests and troubleshooting docs
