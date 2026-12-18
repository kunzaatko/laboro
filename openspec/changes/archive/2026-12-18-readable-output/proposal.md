## Why

Command output prints raw numbers (`101209 tokens`, `0.000633 USD`, `117.74 MiB` next to `20457000`), mixes ad-hoc formatters, and has no visual structure beyond indentation. Long reports such as `index status` and `laboro usage` are hard to scan.

## What changes

- One formatting module for every number a human reads: counts with short-scale suffixes (`1.3K tokens`), byte sizes in IEC units (`19.5 MiB`), US-dollar costs with significant digits and no scientific notation (`$0.0016`), percentages, rates and latencies, all rounded to the shown precision. Built on `numfmt` (scales, separators) with Laboro's own rounding.
- `console` styles the text output on a terminal: bold section titles, dimmed labels and secondary values, coloured outcomes (ok, failed, refused). Without a terminal, or with `NO_COLOR`, the output stays plain.
- JSON outputs keep exact, unformatted numbers.

## Impact

- `semantic-index-sync`: one added requirement on text-output formatting.
- New dependencies `numfmt` (number scales) and `console` (already in the tree through `comfy-table` and `indicatif`).
- Text output changes everywhere numbers appear; snapshot and text tests change with it.
