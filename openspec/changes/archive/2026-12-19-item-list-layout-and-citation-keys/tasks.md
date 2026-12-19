## 1. Schema

- [x] 1.1 Add every Zotero item field missing from `ReadItemData` as an optional string (from the local API's `itemFields`), regenerate, adapt the code (D3).

## 2. Selection

- [x] 2.1 Citation key resolution with Zotero quick search and an exact `citationKey` filter, ambiguity error, on every command with `--item` (D1, D2).
- [x] 2.2 Tests: httpmock resolution (one match, several, none, a search hit whose `citationKey` differs); a local write integration test that sets a citation key on a temporary item and selects it.

## 3. Listing

- [x] 3.1 Terminal layout with width-fitted columns and styling; piped tab-separated output with the citation key column (D4).
- [x] 3.2 Docs: items page and selector tables.
