## MODIFIED Requirements

### Requirement: Zotero consumer contracts SHALL be concrete domain types
The `zotero` module SHALL own concrete contracts for consumer-required metadata,
content/full-text, read options, version/page values, write outcomes, partial
failures, conflicts, and domain errors. SDK types SHALL be mapped inside
`zotero` and SHALL NOT appear in MCP schemas, indexing contracts, or Qdrant
payload contracts. Changes to generated standard-response representations SHALL
be adapted within `zotero` without changing consumer-visible domain error
contracts.

#### Scenario: A library tool serializes a Zotero result
- **WHEN** a library tool produces a result envelope
- **THEN** it maps Zotero contracts to MCP schemas without exposing generated
  SDK types in the MCP schema

#### Scenario: A standard response component is regenerated
- **WHEN** generated-client response representations change because an operation
  reuses a standard OpenAPI response component
- **THEN** Zotero consumers continue to receive the same concrete domain error
  and conflict contracts
