## Why

`item enrich --apply` writes every planned item at once. Over a collection, some translations are wrong or only partly right, and the only way to keep them out is to name the other items one by one.

## What Changes

- `laboro item enrich --apply --interactive` (`-i`) shows one planned item at a time and asks what to do with it before writing it:
  - `y` apply it, `n` skip it, `e` choose its fields, `a` apply it and all remaining items without asking, `q` stop (skip the rest), `?` help.
- `e` opens a checkbox list of the item's changes: the empty fields to fill (checked), the conflicting fields with both values (unchecked; ticking one overwrites the item's value), and the PDF to attach (checked). Keys: `j`/`k` or the arrows move, `g`/`G` go to the first or last line, space toggles, `a` toggles all, Enter confirms, Esc or `q` returns to the item.
- Each accepted item is written before the next one is shown, so stopping keeps what was accepted.
- A skipped item gets the new status `declined`.
- `--interactive` needs `--apply` and a terminal, and cannot be combined with `--json`.
- Only the interactive review can overwrite a conflicting value; `--apply` without it and `zotero_enrich_items` still never do.

## Capabilities

### Modified Capabilities

- `zotero-metadata-translation`: interactive review of an enrichment; overwriting conflicts there only; the `declined` status.

## Impact

- `src/zotero/translation/operation.rs`: writes item by item, with an optional review of each before its write.
- `src/delivery/cli.rs` and a small terminal prompt and checkbox list on `console` (no new dependency).
- MCP: `EnrichStatus` gains `declined` in the tool's output schema; the MCP tool never produces it.
- Docs: `docs/` page on adding and enriching items.
