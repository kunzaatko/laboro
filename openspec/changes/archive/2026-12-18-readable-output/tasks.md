## 1. Formatting

- [x] 1.1 `crate::format` (count, counted, bytes, usd, percent, rate, millis, duration) on numfmt with Laboro rounding; unit tests per rule and rounding edge (999,960; 1,399; 0.0000126).
- [x] 1.2 Apply to every text output: status, sync/extract/rebuild progress and summaries, spend tables, `laboro usage`, eval, search, config path.

## 2. Styling

- [x] 2.1 `console` styles: section titles, labels, outcomes; per stream; plain without a terminal or with `NO_COLOR`.

## 3. Verification

- [x] 3.1 Snapshots and text tests updated; JSON unchanged.
- [x] 3.2 `just format`, clippy, `just test`, `just docs-build`, `openspec validate --strict`.
