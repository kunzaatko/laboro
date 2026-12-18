## 1. Progress model

- [x] 1.1 Per-target weighted completion and run-measured stage weights in the live progress state (D1, D2); clamp to never decrease.
- [x] 1.2 Extraction estimate from elapsed time and measured seconds per page; use MinerU's reported progress if its task status has it (D3).

## 2. Display and tests

- [x] 2.1 Lane lines with `(est.)`, overall bar and time left from weighted progress (D4).
- [x] 2.2 Unit tests of the progress arithmetic with simulated events and clocks.

## 3. Documentation

- [x] 3.1 Indexing page: how progress and time left are estimated.

## 4. Revision after review

- [x] 4.1 Drop benchmark defaults and the time-based extraction estimate; documents in flight count once their stages are measured (D2, D3).
- [x] 4.2 One-document spinner with the current step; `no estimate until a document completes`; lane entries with parsing time (D4).
- [x] 4.3 Docs and spec updated.
