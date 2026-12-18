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
