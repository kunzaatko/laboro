# zotero-module-boundary Specification

## Purpose
Keep all Zotero implementation inside the bounded `zotero` module, so that MCP tools and indexing depend only on its capabilities and domain types, never on generated clients or routing.

## Requirements

### Requirement: Zotero implementation SHALL be encapsulated in a bounded internal module
The system SHALL organize Zotero interaction under a `zotero` module whose root
provides a curated `pub(crate)` capability surface. Generated SDK inclusion,
request construction, request policy, typed transport wrappers, verification,
backend selection, and generic service implementation SHALL remain private.

#### Scenario: A consumer needs Zotero data
- **WHEN** `library_tools` or `indexing::ingest` needs configured-library data
- **THEN** it uses concrete contracts and capability methods without accessing
  generated SDK types, raw clients, or request builders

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

### Requirement: Typed client routing SHALL remain internal and preserved
`ZoteroDriver` SHALL retain typed local/remote composition. The concrete
selected-read facade SHALL preserve one-time validated-local-first selection,
authenticated remote fallback, and no reselection after operation failure. The
write capability SHALL select local-first writes with authenticated remote
fallback under the same rules, choosing once before the first write.

The system SHALL NOT replace this facade with `dyn ReadService` or introduce a
trait solely to hide implementation details.

#### Scenario: A consumer reads Zotero content
- **WHEN** a consumer uses the curated read capability
- **THEN** the driver selects local when validated, otherwise authenticated
  remote, without exposing either client type

#### Scenario: A consumer writes Zotero content
- **WHEN** a consumer uses the write capability
- **THEN** the driver selects the authorised local write path when available,
  otherwise authenticated remote, without exposing either client type

#### Scenario: A translation operation writes
- **WHEN** a metadata-translation operation writes and the local API supports writes
- **THEN** it writes through the local API without exposing either client type

### Requirement: MCP and indexing SHALL depend only on Zotero capabilities and contracts
`zotero` SHALL NOT import MCP routers or MCP request/response models.
`indexing::ingest` MAY depend on curated read capabilities/contracts, but SHALL
NOT depend on `library_tools`, MCP schemas, SDK types, request builders, or
local/remote client types. OCR, chunking, state, and retrieval receive domain
inputs via orchestration rather than Zotero transport objects.

#### Scenario: Ingestion selects attachment content
- **WHEN** indexing needs metadata, full text, or attachment content
- **THEN** it obtains concrete values through the curated Zotero read surface
  and passes domain values downstream
