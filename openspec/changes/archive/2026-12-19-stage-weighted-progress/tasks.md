## 1. Estimates

- [x] 1.1 Per-stage measurements: extraction seconds per page from parse start to result; enrichment and embedding working time per unit, excluding queue time (D2).
- [x] 1.2 Stage time left and the composed overall time left with the pipeline rule; unknown until measured (D1, D3).

## 2. Display

- [x] 2.1 Stage bars (extract, enrich, embed) with time left, waves while unknown; no write bar (D2).
- [x] 2.2 Overall row as a share of the estimated total time, never decreasing (D3).
- [x] 2.3 Item list with spinners, clocks, italic truncated titles, stages with ✓, fade and removal, height cap (D4); one-document layout (D5).
- [x] 2.4 One duration format and the 100 ms / 1 s redraw (D6).
- [x] 2.5 Header trees for indexes and embeddings (D7).
- [x] 2.6 `extract`, `rebuild`, `eval`, `item enrich` and `item add` (D8); styling (D9).

## 3. Tests and docs

- [x] 3.1 Unit tests of the estimates with simulated clocks and of the item line states; a display test with a hidden draw target.
- [x] 3.2 Indexing and items docs: the layout, how estimates are made, an example.
