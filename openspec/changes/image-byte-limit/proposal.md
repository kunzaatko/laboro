## Why

Image embedding providers limit the image bytes of one request as well as its pixels: OpenRouter's Cohere Embed 5 rejects requests over 20,971,520 decoded image bytes ("total number of image bytes must be at most 20971520"). A paper with many large figures then fails to index, because batches only respect `max_image_pixels`.

## What Changes

- `[embeddings.NAME]` accepts an optional positive `max_image_bytes`: the decoded image bytes one request may carry. Batches close before the image that would pass it, as they do for `max_image_pixels`.
- An image alone over `max_image_bytes` gets no image vector from that endpoint, and the run notes it, as for `max_image_pixels`. The limit is part of the image vectors' definitions.

## Capabilities

### Modified Capabilities

- `semantic-index-configuration`: the image size limit and the per-request image limit cover bytes as well as pixels.

## Impact

`src/config/grammar.rs`, `src/config/profiles.rs`, `src/semantic/embedding.rs`, `src/semantic/sync.rs`, `src/semantic/profiles.rs`, `src/config/sample.toml`, `docs/configuration.md`.
