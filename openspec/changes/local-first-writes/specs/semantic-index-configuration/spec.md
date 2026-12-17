## ADDED Requirements

### Requirement: The Zotero namespace SHALL select the write backend
`[zotero]` SHALL accept `write_backend` with the values `auto` (default: local when write-capable and authorised, otherwise web), `local` (never the web API) and `web` (never the local API). A per-call override (`--write-backend`, MCP `write_backend`) SHALL take precedence over it.

#### Scenario: Web-only writes
- **WHEN** `write_backend = "web"` and Zotero is running with a write-capable local API
- **THEN** writes go through the web API
