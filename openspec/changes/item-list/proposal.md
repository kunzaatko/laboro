## Why

Selecting many items from the command line means repeating `--item` once per key, and there is no way to see the library's metadata from the CLI. A machine-readable listing piped through `jq` into the other commands (`item enrich`, `index sync`) makes batch work scriptable: list, filter, act.

## What Changes

- **Lists after selector flags.** `--item` and `--collection` accept one or more values per flag (and multi-line values, one per line), and stay repeatable, on every command that has them (`index extract|sync|status`, `item enrich`, `item list`; `item add --collection` and `--tag`): `--item KEY1 KEY2 KEY3`.
- **Collections by key.** `--collection` selects by exact collection name or by collection key, so the `collections` keys of a listing can be passed back.
- **`laboro item list`.** Lists the metadata of the selected top-level items (`--item`, `--collection`, `--all`; all items when no selector is given): one line per item (key, item type, year, title) on a terminal or pipe, or with `--json` a JSON array of the items' full Zotero `data` objects for `jq`. Read-only.

## Capabilities

### New Capabilities
- `zotero-item-listing`: `item list`, its selectors and output formats.

### Modified Capabilities
- `semantic-index-sync`: the selector options accept several values per flag and collections by key.

## Impact

- `src/delivery/cli.rs` (selector arguments, `item list`), `src/zotero/indexing_service.rs` (collection by key), docs (items, indexing).
- Positional arguments after a multi-value flag are taken as its values: write identifiers before `--item`, or end the list with `--`.
