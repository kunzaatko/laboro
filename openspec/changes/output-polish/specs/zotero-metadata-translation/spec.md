## MODIFIED Requirements

### Requirement: The CLI SHALL offer the same operations
`laboro item add IDENTIFIER...` and `laboro item enrich` SHALL perform the lookups, additions and enrichment of the MCP tools. `item enrich` SHALL take identifiers or the selectors `--item`, `--collection` and `--all` (regular top-level items only). Both SHALL print one row per identifier or item with a change symbol, then for enrich one row per planned field and conflict, and a summary; accept `--json`, and exit non-zero if any lookup or write failed.

#### Scenario: Enrich a collection
- **WHEN** a user runs `laboro item enrich --collection Thesis`
- **THEN** every regular item in the collection and its subcollections is planned and nothing is written

#### Scenario: Planned fields
- **WHEN** a preview fills `abstractNote` and keeps a differing `date`
- **THEN** the item's rows include `+ abstractNote: …` and `~ date: keeps …`
