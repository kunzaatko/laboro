## Why

A model that repeats itself writes until its output limit. The answer is cached and folded into its chunk's text, which then exceeds the embedding provider's input limit (62,308 tokens against 32,768), so the whole attachment fails after its enrichment was paid for.

## What Changes

- `[models.NAME].max_output_tokens` (default 4096) is sent as `max_tokens`. An answer that reaches it is dropped and noted; it stays cached, so it is not requested again. Cached answers longer than the limit are dropped too.
- `[embeddings.NAME].max_input_tokens` (optional): a chunk text estimated over it (2 characters per token) leaves out element descriptions from the last, then its context note, and the run notes it.
- Neither is a cache key or fingerprint input.

## Impact

- `src/semantic/enrich.rs`, `src/semantic/profiles.rs`, `src/semantic/sync.rs`, `src/config/`.
- Docs: configuration and chunking pages, sample config.
