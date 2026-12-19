## Decisions

### D1. Resolution order of an `--item` value

1. An 8-character Zotero key of an item in the library.
2. A citation key: one quick search per value (`q=<value>&qmode=everything`, local or web like the other reads), keeping top-level items whose `citationKey` equals the value exactly (case-sensitive, as Better BibTeX keys are). One match selects it; several are an error listing their keys and titles.
3. An exact title, as before.

A value matching nothing is reported as today. The search also matches child notes and attachments and other fields containing the value, hence the exact filter on `citationKey`.

### D2. Citation keys come from Zotero's field

Only the `citationKey` field is used, on the local and the web API alike (Better BibTeX keeps it filled). Keys that live only in `extra` or in Better BibTeX's own database are not read.

### D3. The read schema names every field

`ReadItemData` gains every field in Zotero's `itemFields` (123 at the time of writing, fetched from the local API) as an optional string; the 45 already named keep their schemas. `additionalProperties` stays so that fields added by future Zotero versions still pass through. Write schemas already keep every field through `additionalProperties` and are not changed.

### D4. List layout on a terminal

Columns: key (dim), citation key, item type, year, title (italic), under bold headers. Every column but the title takes its widest value; the title gets the rest of the terminal width and is truncated with `…`; when the terminal is too narrow even for the other columns, the citation key and item type columns are dropped in that order. Piped output: tab-separated `key, item type, year, citation key, title`, never truncated, no styling.

## Implementation notes

- D3: `ReadItemData` names 122 of the 123 fields; `extra` stays undeclared because typify names the type's flattened map `extra` (a declared `extra` property would collide). The 95 missing fields were inserted after `libraryCatalog` in `itemFields` order, without reformatting the document.
- D1: a value shaped like an item key (eight upper-case letters or digits) is still read as a key only, as before; only other values go through the citation key search and then the title search. Better BibTeX keys contain lower-case letters, so they never take the key path.
- D1: `ItemSelector::ExactTitle` became `ItemSelector::CitationKeyOrTitle(value)`, which keeps the raw value (citation keys are case-sensitive; titles are normalized when compared). The title search and the new citation key search share one paged quick-search helper. A failed citation key search is an error, not a fallback to titles; local-first routing is unchanged (the whole resolution runs on one backend, like the title search).
- D1: an ambiguous citation key is `IndexingSourceError::AmbiguousCitationKey`, whose message lists each item as `KEY [itemType] "title" by creators (date)`, separated by `; `; `index extract|sync|status` fail on it as on an ambiguous title.
- D4: "too narrow" means the title would get fewer than 20 columns; the citation key column is then dropped, then the item type column. When the terminal size is unknown, 80 columns are assumed. An empty selection prints nothing (no header). Cells, in both layouts, have control characters turned into spaces (`safe_text`), not only tabs and newlines.
- The MCP `zotero_enrich_items` tool still takes item keys only; citation keys apply to the CLI `--item` selectors.
