## Why

Enriching a `journalArticle` from a DOI that translates to a `conferencePaper` left the journal title empty (bead `ZoteroMCP-3lr`). The merge filled only fields with the same name in both types, so `proceedingsTitle` never reached `publicationTitle`, although Zotero's schema maps both to the base field `publicationTitle`. Zotero desktop moves values along base fields when an item changes type; enrichment should too.

## What Changes

- A translated field that the item's type lacks fills the item's field with the same base field, if the item has one (for example `proceedingsTitle` → `publicationTitle`, `repository` → `publisher`). The usual rules apply: only empty fields are filled, differing values are conflicts.
- Fields with no counterpart are still listed in the type warning.

## Capabilities

### Modified Capabilities
- `zotero-metadata-translation`: the enrichment merge maps fields across item types through base fields.

## Impact

- `src/zotero/item_schema.rs` (base-field lookup), `src/zotero/translation/merge.rs` and its two callers.
