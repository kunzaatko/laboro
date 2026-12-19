## Why

The text output mixes conventions, and the user's review (TODO.md) lists where it gets in the way:

- Estimates read like measurements: `index status` prints an estimated cost as `$1.20` next to recorded costs, and the item list marks estimated pages with `~`.
- Plans are hard to scan: `index sync --dry-run` prints the action as a padded word, `item enrich` packs the planned fields into `fill=a,b`, and `-` means "skipped" in some plans while a diff reads it as a deletion.
- Warnings and notes during progress runs have no common shape (`index: …`, `warning: …`, `FAILED …`), and log events print with timestamps and module paths.
- `index status` says `vectors match` without saying what is compared, and does not show how much storage a collection takes.
- Lines with long titles wrap on a terminal.

## What Changes

- **≈ for estimates:** every estimated value in text output is preceded by a dim `≈` (`≈ $1.20`, `≈ 120 pages`); measured and recorded values have none. Words such as "estimate" and "(some page counts estimated)" go.
- **Git-like plans:** plan and result rows start with a change symbol: green `+` (new: index, add, fill a field), yellow `~` (change: re-index, metadata update, a kept conflict), red `-` (delete), dim `=` (unchanged, cached, skipped), red `!` (failed). `item enrich` lists each planned field and conflict on its own row. Without colours the symbols stay; the `key=value` summary lines are unchanged. `index status` colours its coverage counts the same way.
- **Log lines:** warnings, errors and notes share one format, a styled level marker (`error:`, `warning:`, `note:`) and the message, always on their own line: during a progress run they are printed through the display. `tracing` events use the same format.
- **`index status` Qdrant section:** `layout matches config` / `layout differs (…)` replaces `vectors match` / `vectors differ`; each collection shows its storage, `vectors 3.4 MiB, payload 988 KiB`, read from Qdrant's REST telemetry. A new optional `[qdrant].rest_url` (default: the gRPC URL's host on port 6333) addresses it with the same API key. A failed telemetry request shows the size as unknown and does not fail the section.
- **Long lines:** plan, result and item rows with titles shorten the title to fit the terminal width on a terminal; piped output keeps them whole.

## Capabilities

### Modified Capabilities

- `semantic-index-sync`: plan and result rows, log lines, estimates, status wording and collection sizes, title truncation.
- `semantic-index-configuration`: `[qdrant].rest_url`.
- `zotero-metadata-translation`: `item enrich` and `item add` rows.

## Impact

`src/delivery/{output,status,cli}.rs`, `src/semantic/{progress,sync,extract,qdrant}.rs`, `src/config/{grammar,mod}.rs` and `sample.toml`, docs (indexing, items, configuration). JSON output gains collection sizes; JSON and the `key=value` summary lines are otherwise unchanged. No new dependency.
