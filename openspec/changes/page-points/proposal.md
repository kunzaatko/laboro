Split from the former `multimodal-vectors` change, where page points were phase 4. Page text points are built on the branch `feat/page-points`: the main line removed them in `refactor(semantic): move page points to their own change`, and that branch reverts it. Page rendering and page image vectors are open.

## Why

Some questions are answered by a whole page rather than a passage: a page of results, a diagram with the text around it, a layout whose meaning is visual. Late-interaction page embeddings (ColPali-style multivectors) retrieve such pages without OCR, and a page image is the input they need.

Page text points were built and measured first (`docs/benchmarks.md`, section on element and page points, on `feat/page-points`): alone they ranked below chunks, and fused with the hybrid chunk profile they changed nothing at rank 1. So page text points stay opt-in, and the case for page points rests on page images, which need a PDF renderer.

## What Changes

- **Page points** (built). Level `page`: one point per PDF page with text, whose `page` root holds the page number and the page Markdown exactly as the page resource serves it.
- **Page text vectors** (built). A page-level vector embeds the page Markdown after its `context` lines (`title`, `abstract`).
- **Page hits** (built). Page hits carry the page Markdown as their text, the page number, its link and its resource URI; `index eval` matches them by page and `contains`.
- **Page rendering** (open). MinerU returns no page renders, so page images need a renderer in Laboro (design D2).
- **Page image vectors** (later). An image vector, or a ColPali multivector through `multivector-rescoring`, over the rendered page.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: level `page`.
- `semantic-point-payload`: page points.
- `semantic-search`: page hits.

## Impact

- Built: `src/semantic/index.rs` (page payload and point IDs), `src/semantic/sync.rs` (page sources, reading the cached `markdown.md`), `src/semantic/profiles.rs` and `src/config/profiles.rs` (the page level), `src/semantic/search.rs` and `src/semantic/eval.rs` (page hits), the docs and the sample configuration.
- Open: a PDF renderer behind a cargo feature (D2), page image or multivector vectors.
- **Privacy:** with page image vectors, hosted providers receive rendered pages of the user's papers.
- Builds on `hierarchical-points` (attachment-level points next to chunks, adapters with image input); page multivectors need `multivector-rescoring`.
