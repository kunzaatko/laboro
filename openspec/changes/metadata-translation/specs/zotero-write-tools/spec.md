## ADDED Requirements

### Requirement: Metadata-translation tools SHALL write through the web API
Besides the three core write tools, `zotero_lookup_identifier` (with `add: true`) and `zotero_enrich_items` (with `apply: true`) SHALL write to the active configured library, and only through the Zotero web API, without per-call library parameters. Without those toggles they SHALL NOT write.

#### Scenario: An identifier is added to the library
- **WHEN** a caller adds an identifier with `zotero_lookup_identifier` and `add: true`
- **THEN** the item is created through the Zotero web API for the active configured library, even if the local API is reachable
