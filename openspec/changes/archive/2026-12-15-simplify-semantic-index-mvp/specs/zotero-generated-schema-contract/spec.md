## ADDED Requirements

### Requirement: SDK generation SHALL use only the checked-in OpenAPI document
The build SHALL generate the Zotero client and its HTTP mock helpers from `openapi/zotero-web-api.json` alone, without network access, catalog snapshots, provenance files, overlays, or post-processing of the generated code with `syn`. Fields that MCP read tools need SHALL be declared directly in the checked-in OpenAPI document.

#### Scenario: Clean offline build
- **WHEN** the crate is built without network access
- **THEN** the client and mock helpers are generated from the OpenAPI document and the MCP tool-surface snapshots are unchanged
