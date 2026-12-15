## MODIFIED Requirements

### Requirement: Zotero consumer contracts SHALL be concrete domain types
The `zotero` module SHALL own concrete contracts for consumer-required metadata,
content/full-text, read options, version/page values, write outcomes, partial
failures, conflicts, and domain errors. SDK types SHALL be mapped inside
`zotero` and SHALL NOT appear in MCP schemas, indexing contracts, or Qdrant
payload contracts. Internally, generated-client calls that require an approved
shared Zotero parameter concept SHALL use that concept's canonical generated
schema type rather than operation-specific duplicate types. Changes to
generated standard-response representations SHALL be adapted within `zotero`
without changing consumer-visible domain error contracts.

#### Scenario: A library tool serializes a Zotero result
- **WHEN** a library tool produces a result envelope
- **THEN** it maps Zotero contracts to MCP schemas without exposing generated
  SDK types in the MCP schema

#### Scenario: An internal service calls multiple generated operations
- **WHEN** the internal Zotero service supplies the same approved shared
  parameter concept to more than one generated operation
- **THEN** it uses the canonical generated schema type while keeping that type
  internal to the Zotero module

#### Scenario: A standard response component is regenerated
- **WHEN** generated-client response representations change because an operation
  reuses a standard OpenAPI response component
- **THEN** Zotero consumers continue to receive the same concrete domain error
  and conflict contracts
