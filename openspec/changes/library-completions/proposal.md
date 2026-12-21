## Why

Item and collection arguments take Zotero keys or exact titles, which are tedious to type. Index and profile names have to be looked up in the configuration.

## What Changes

- A library map cache (`<cache_dir>/library/<library>.json`) of item keys with titles, collection keys with paths and tags, updated by every listing the CLI or MCP server does.
- Shell completion of `--item`, `--collection`, `--scope` and `--tag` from the map (nothing until it exists), file paths for `--config` and `--queries`, and of `--index` and `--profile` from the configuration.

## Impact

- `src/zotero/library_map.rs` (new), `src/zotero/driver.rs`, `src/delivery/completion.rs` (new), `src/delivery/cli.rs`, MCP collection listing; `docs/cli.md`.
- No Zotero request is made while completing.
