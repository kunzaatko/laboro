## 1. Selectors

- [x] 1.1 `num_args = 1..` on `--item` and `--collection` (index scope, `item enrich`, `item list`) and on `item add --collection`/`--tag`; parsing tests including repeats and `--`.
- [x] 1.2 Collections by key or exact name (key first); test.

## 2. `item list`

- [x] 2.1 Command with the selectors (default `--all`) and `--json`; selection reuses the parent resolution; dedup in order.
- [x] 2.2 Output: JSON array of `data` objects; tab-separated lines (key, type, year, title); tests.

## 3. Documentation

- [x] 3.1 Docs: `item list`, multi-value flags, jq recipes, the `--` caveat; selector text in indexing docs.
