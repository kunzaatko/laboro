## Decisions

### D1. One module, `crate::format`

Every human-facing number goes through `crate::format` (crate root, next to `text`, because `semantic` renders some reports, such as the eval table): `count`, `counted` (with a noun), `bytes`, `usd`, `percent`, `rate`, `millis`, `duration`. Nothing else formats numbers for people; JSON serializes raw values.

### D2. Rounding is Laboro's, scales are numfmt's

`numfmt` 1.2 truncates at the precision (1,399 with one decimal gives `1.3 K`) and switches to scientific notation below 0.001 (`$1.26e-5`). Laboro rounds the value at the precision of its scale first and hands numfmt the rounded value, so 1,399 gives `1.4K` and 999,960 gives `1M`. Custom scales fix the labels: counts use `K`, `M`, `B` without a space (`1.3K`); bytes use IEC units with a space (`KiB`, not numfmt's `kiB`).

| Kind | Rule | Examples |
|---|---|---|
| count | below 1,000 exact; above, one decimal under 100 of the unit and none above | `999`, `1.3K`, `13.5K`, `101K`, `2.4M` |
| bytes | IEC, one decimal | `512 B`, `90.3 KiB`, `19.5 MiB` |
| usd | two decimals from $1 with thousands separators; below $1 two significant digits, never scientific; zero is `$0` | `$1,234.50`, `$1.24`, `$0.013`, `$0.0016`, `$0.000013` |
| percent | one decimal, a trailing `.0` dropped | `0%`, `80%`, `80.4%`, `100%` |
| rate | one decimal below 100, then as count | `8.5`, `210`, `1.1K` |
| millis | whole ms below a second, then as duration | `119ms`, `7.7s` |
| duration | the existing compact form | `4.2s`, `2m 05s`, `1h 03m` |

Exact on purpose: the `key=value` summary lines that scripts parse, embedding dimensions, recall and MRR (fractions with three decimals), configuration values, and every `--json` output.

Costs stay in US dollars: every provider bills in them, so there is no currency setting.

### D3. Styling with `console`

Section titles bold, row labels dim, outcomes coloured (green ok, red failed, yellow refused or skipped). `console` decides per stream (stdout for reports, stderr for progress) whether colours are enabled: never without a terminal, never with `NO_COLOR` (any value, as `console` reads it), and always with `CLICOLOR_FORCE=1`. Plain output keeps its current line shapes so scripts that read it keep working, apart from the numbers.
