## 1. Progress model

- [ ] 1.1 Per-target weighted completion and run-measured stage weights in the live progress state (D1, D2); clamp to never decrease.
- [ ] 1.2 Extraction estimate from elapsed time and measured seconds per page; use MinerU's reported progress if its task status has it (D3).

## 2. Display and tests

- [ ] 2.1 Lane lines with `(est.)`, overall bar and time left from weighted progress (D4).
- [ ] 2.2 Unit tests of the progress arithmetic with simulated events and clocks.

## 3. Documentation

- [ ] 3.1 Indexing page: how progress and time left are estimated.
