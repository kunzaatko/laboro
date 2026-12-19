## Why

- `laboro item list` prints tab-separated lines whose columns do not line up and whose long titles wrap on a terminal.
- Items can be selected by key or exact title; titles are long and keys opaque. Zotero items carry citation keys (the `citationKey` field, filled by Better BibTeX or by hand), which are short and unique, but Laboro cannot select by them.
- The generated read type names only 45 of Zotero's 123 item fields; `citationKey` is among the missing ones, so it is reachable only as an untyped extra.

## What Changes

- On a terminal, `item list` fits its columns to the terminal width: key, citation key, item type, year and the title truncated to the remaining width; headers bold, keys dim, titles italic. Piped output keeps tab-separated lines, untruncated, now with a citation key column before the title.
- `--item` accepts citation keys on every command that has it. A value that is not an item key is looked up with Zotero's search (`q`, `qmode=everything`) and matched exactly against `citationKey`; a citation key shared by several items is an error naming them; otherwise an exact title as before.
- The OpenAPI read item schema names every field Zotero's `itemFields` lists, as optional strings.

## Capabilities

### Modified Capabilities

- `zotero-item-listing`: terminal layout, citation key column and selection by citation key.
- `zotero-generated-schema-contract`: the read item schema covers every Zotero field.

## Impact

`openapi/zotero-web-api.json` (`ReadItemData`), the item selector resolution shared by `index` and `item` commands, `item list` rendering, docs (items page, indexing selectors). The `--json` output is unchanged in shape (fields that were extras become typed, with the same names).
