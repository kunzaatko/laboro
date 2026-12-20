## Context

Split from the former `multimodal-vectors` change (phase 4, decision D5 and the page parts of D7). Page text points were built with phase 1 of that change and live on `feat/page-points`.

## Decisions

### D1. Page text points, as built

- **One point per page with text.** A page point holds `page.number` and `page.markdown`, the slice of MinerU's `markdown.md` that `laboro://attachments/{key}/pages/{n}` serves: the outline's `pages_text` slices both, with image links rewritten to resource URIs. Pages without text get no point.
- **Only on demand.** Page points are written only by an index with a page-level vector, which reads the cached `markdown.md` next to `structured_content.json`.
- **Point IDs.** UUIDv5 over `library:page:attachment:fingerprint:number`, so levels never share an ID.
- **Fingerprint.** The attachment fingerprint covers page-level vector definitions like chunk and element ones, in configuration order; an index without page vectors keeps its fingerprint.
- **Composition.** A page vector composes its `context` lines (`title`, `abstract`), a blank line, then the page Markdown; it takes no `parts`, `blocks` or `fields`.
- **Payload neighbours.** `links.pages` holds the link of `page.number`, and metadata-only updates read a point's pages from `chunk.pages`, `element.page` or `page.number`.
- **Two-step search** (`documents`) restricts page prefetches like chunk and element prefetches.
- **Eval matching.** A page hit matches on its page number and `contains` against its Markdown.
- **MCP.** A page hit is no section's, so the section lookup skips it; its page resource is in `resources`.
- **No page profile.** The former D6 suggested a `pages` profile; it is withdrawn with the element profiles (`hierarchical-points` D6), and `config init` shows only the page vector example.

### Page text results

Measured on the 48 evaluation queries with 106 page points of the 7 papers (`docs/benchmarks.md`, on `feat/page-points`): pages alone (dense) reached recall@1 0.604 and MRR 0.691 against 0.667 and 0.805 for the hybrid chunk profile; fusing a page vector into that profile with RRF changed nothing at rank 1 (recall@5 0.979 to 1.000).

### D2. Page images: render locally (former D5)

MinerU 4.4.6 returns no page renders: its result ZIP holds `markdown.md`, the JSON files and `images/` with figure, chart, table and equation crops only, and `/v1/tasks` has no render option. So page images need a renderer in Laboro.

| Crate | Licence | Fit |
|---|---|---|
| `hayro` 0.10 | Apache-2.0 OR MIT | Pure Rust, no system library, MSRV 1.92; robustness on hostile files still maturing |
| `pdfium-render` | MIT/Apache | Reference quality; needs libpdfium at run time or a per-platform static build |
| `mupdf`, `pdfium` (pdfium-rs) | AGPL-3.0, GPL-3.0 | Ruled out by licence |

Decision: page text points first (task 1.1). For page images, `hayro` behind a cargo feature, rendering in `spawn_blocking` with a page-size cap, unless its output fails on the test library; then `pdfium-render`.

### D3. Page image vectors (later work)

A rendered page can feed:
- **a dense image vector**, through an adapter with image input (`hierarchical-points` D3: `vllm` `messages`, `jina`, `voyage`, `cohere`);
- **a ColPali-style multivector** (ColPali, ColQwen) through vLLM's `/pooling` with `task = "token_embed"` or Jina v4's `return_multivector`, used only in a rescore stage (`multivector-rescoring`).

Storage, at float32: a ColPali-style page is 700–1,030 vectors of 128 dimensions, 360–530 KB per page. Qdrant's PDF tutorial keeps a mean-pooled version (about 32 vectors per page) for the first stage and the full multivector with `m = 0` for rescoring only.

## Risks

- **Renderer robustness:** a pure-Rust renderer may fail or be slow on hostile PDFs; rendering runs off the async runtime with a page-size cap, and a page that fails to render gets no image vector.
- **Storage:** page multivectors dominate the index size, as in D3.
