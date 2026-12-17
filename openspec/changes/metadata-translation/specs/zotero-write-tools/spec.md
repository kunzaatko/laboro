## ADDED Requirements

### Requirement: Metadata-translation tools SHALL write local-first
Besides the three core write tools, `zotero_lookup_identifier` (with `add: true`) and `zotero_enrich_items` (with `apply: true`) SHALL write to the active configured library without per-call library or backend parameters: through Zotero's local API when it is available and authorised, otherwise through the web API, as the metadata-translation capability specifies. Without those toggles they SHALL NOT write. The three core write tools keep writing through the web API.

#### Scenario: An identifier is added while Zotero 10 runs
- **WHEN** a caller adds an identifier with `zotero_lookup_identifier` and `add: true`, and the local API supports writes and is authorised
- **THEN** the item is created through the local API for the active configured library and `context.source` is `local-api`

#### Scenario: An identifier is added without a local API
- **WHEN** a caller adds an identifier with `add: true` and Zotero is not running
- **THEN** the item is created through the Zotero web API and `context.source` is `web-api`
