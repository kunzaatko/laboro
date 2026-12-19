## Decisions

- **One table per endpoint, keyed by quantity.** The unit follows from the key: `input`, `output`, `cached` and `cache_write` are dollars per million tokens, `searches` dollars per thousand searches. Each namespace has its own key set (`input` for embeddings; `input`, `output`, `cached`, `cache_write` for enrichment; `searches`, `input` for rerankers) and rejects the others, so a misplaced key fails loading instead of being ignored.
- **`cache_write` is a price, not a surcharge.** Cache-written prompt tokens are part of the prompt tokens and are priced at `cache_write` instead of `input`, as before; `cached` and `cache_write` default to `input`. The key is `cache_write`, matching the `cache_write_tokens` the providers report.
- **All keys are optional.** An absent `price`, an empty one or a missing needed key leave the cost unknown, exactly as the absent `price_per_*` keys did. Currency stays implicit US dollars.
- **No migration.** The former keys are rejected by the strict grammar like any unknown key; the error gains a one-line hint naming the `price` table, since the keys were documented until this change.
- **Internals unchanged.** The resolved `Prices` and the report-time pricing in `semantic::usage` keep their shape and semantics; only the grammar and its resolution change. Validation errors name the key as `<namespace>.price.<key>`.
