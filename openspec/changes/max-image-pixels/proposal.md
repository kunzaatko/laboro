## Why

Image embedding providers limit the size of an image. A figure over the limit fails its batch with HTTP 400 on every run, so its attachment can never be indexed although only one figure's image vector is affected.

## What Changes

- `[embeddings.NAME].max_image_pixels`: an image with more pixels (read from its JPEG or PNG header, without decoding) gets no image vector, and the run notes it. The element keeps its other vectors.
- The limit is part of image vectors' definitions, so changing it re-indexes them; it is not part of the embedding space or the cache key.

## Impact

- `src/config/{grammar,profiles}.rs`, `src/semantic/{cache,embedding,profiles,sync}.rs`, `src/config/sample.toml`, `docs/configuration.md`.
- Spec: `semantic-index-configuration`.
