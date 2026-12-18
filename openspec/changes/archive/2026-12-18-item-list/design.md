## Decisions

### D1. Multi-value flags

`--item` and `--collection` use clap's `num_args = 1..` and stay repeatable; all values form the same deduplicated union as before. Values are separate shell words, so `$(… | jq -r '.[].key')` works for keys (titles with spaces need quoting, one flag per title or a `while read` loop). A multi-value flag consumes the following words until the next flag; `item enrich` identifiers therefore go before `--item` or after `--`. Docs show both. A value holding several lines counts as one value per non-empty line, so a quoted `"$(jq -r …)"` (or a zsh variable, which zsh does not word-split) selects every line.

### D2. Collections by name or key

A `--collection` value that equals a collection key selects that collection; otherwise it is the exact collection name, as before (ambiguous names still fail and list the candidate keys). Keys are 8-character Zotero keys, so a collection whose name is another collection's key is the only ambiguity, and the key wins.

### D3. `item list`

Selection reuses the parent resolution of `index` and `item enrich`: `--item` resolves keys or exact titles (an attachment key selects its parent), `--collection` takes the items of the collection and its subcollections, `--all` (the default without selectors) the library's top-level items. Each item is listed once, in selection order. Output:

- `--json`: a JSON array of the items' Zotero `data` objects as read (every field, including `key`, `version`, `itemType`, `creators`, `tags`, `collections`, `relations`, `dateAdded`, `dateModified`), so `jq` filters work on Zotero's own field names, for example `laboro item list --json | jq -r '.[] | select(.DOI == null or .DOI == "") | .key'`.
- otherwise one tab-separated line per item: key, item type, year (from `date`, empty when none), title.

Reads are local-first like every read; nothing is written and no lock is taken. On a terminal the planning spinner shows while the selection resolves.
