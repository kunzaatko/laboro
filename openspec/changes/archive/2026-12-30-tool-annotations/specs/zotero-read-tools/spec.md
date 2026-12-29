## ADDED Requirements

### Requirement: Every tool SHALL carry MCP annotations
Every tool SHALL carry a `title` and the hints for its worst case: the read tools `readOnlyHint` true; the item, collection and attachment write tools `destructiveHint` true and `idempotentHint` false; `zotero_lookup_identifier` `destructiveHint` false and `idempotentHint` false; `zotero_enrich_items` `destructiveHint` false and `idempotentHint` true. `openWorldHint` SHALL be true only for the tools that call the translation server.

#### Scenario: Client asks before trashing
- **WHEN** a client lists the tools
- **THEN** `zotero_write_items` reports `destructiveHint: true` and `zotero_get_items` `readOnlyHint: true`
