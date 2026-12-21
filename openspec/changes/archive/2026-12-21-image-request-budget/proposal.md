## Why

A provider's image limit applies to all images of one request together ("total decoded image size"), but `max_image_pixels` was checked per image, and only for JPEG and PNG. A MinerU result with WebP figures sent 32 figures of up to 2.3 M pixels in one request, 57,392,433 pixels in total, and the attachment failed.

## What Changes

- `max_image_pixels` bounds a request: an image batch closes before the image that would take it over the limit.
- Image sizes are also read from WebP (lossy, lossless, extended) and GIF headers.

## Impact

- `src/semantic/embedding.rs`, `src/semantic/cache.rs`; configuration docs and sample.
