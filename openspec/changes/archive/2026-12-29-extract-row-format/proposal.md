## Why

`index extract` printed its plan before every run, in `key=value` rows of its own, with a `Totals:` line and its summary twice, unlike `index sync`.

## What Changes

- Extract plan and result rows use sync's columns: change symbol, action, title, attachment key, detail, and for an extraction the time taken.
- A real run prints only the result rows, like sync; `--dry-run` prints the plan and `Totals (dry run): …`.
- The run ends with the summary table on a terminal, else one `index: summary: …` line on stderr.
- `--json` is unchanged, except that an extraction's message is its chunk count.

## Impact

- `src/delivery/cli.rs`, `src/semantic/extract.rs`, `docs/indexing.md`.
