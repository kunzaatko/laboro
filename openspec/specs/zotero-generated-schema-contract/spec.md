# Zotero Generated Schema Contract Specification

## Purpose

Define canonical semantic schemas in the Zotero OpenAPI input so the generated
Rust client can consistently reuse shared API types across operations.

## Requirements

### Requirement: Approved shared Zotero parameter concepts SHALL have canonical schemas

The Zotero OpenAPI input SHALL define one canonical schema for each approved
shared concept: library type, output format, sort field, sort direction, item
search mode, include-trashed flag, and link-wrap flag. Reusable parameters for
those concepts SHALL reference their corresponding canonical schemas.

#### Scenario: A shared list or search parameter is generated
- **WHEN** the generated client is rebuilt from the Zotero OpenAPI input
- **THEN** each approved concept is represented by its canonical generated
  schema type rather than independent operation-specific schema types

### Requirement: Equivalent operation parameters SHALL reference their reusable component

Every operation parameter whose name, location, requiredness, default, and wire
schema match an approved shared concept SHALL reference that concept's reusable
parameter component instead of declaring an inline duplicate.

#### Scenario: An item-list operation uses approved shared parameters
- **WHEN** an item-list operation accepts library type, output format, sort
  field, sort direction, item search mode, include-trashed, or link-wrap
- **THEN** its OpenAPI parameter list references the matching reusable parameter
  component

### Requirement: Semantic distinctions SHALL be retained

The OpenAPI input SHALL retain distinct schemas and parameters for concepts
whose wire shapes are similar but whose identifiers, target domains, defaults,
requiredness, or protocol semantics differ.

#### Scenario: Key and search-mode concepts are modeled
- **WHEN** the input represents collection, item, or saved-search keys, or
  search modes for different target domains
- **THEN** it does not merge them solely because their validation shape or enum
  values are similar

### Requirement: SDK generation SHALL use only the checked-in OpenAPI document
The build SHALL generate the Zotero client and its HTTP mock helpers from `openapi/zotero-web-api.json` alone, without network access, catalog snapshots, provenance files, overlays, or post-processing of the generated code with `syn`. Fields that MCP read tools need SHALL be declared directly in the checked-in OpenAPI document.

#### Scenario: Clean offline build
- **WHEN** the crate is built without network access
- **THEN** the client and mock helpers are generated from the OpenAPI document and the MCP tool-surface snapshots are unchanged

### Requirement: The read item schema SHALL name every Zotero field
The OpenAPI schema of item data returned by reads SHALL name every field in Zotero's item field list as an optional property, and SHALL keep accepting fields it does not name.

#### Scenario: Citation key
- **WHEN** Zotero returns an item whose `citationKey` is set
- **THEN** the generated read type exposes it as a typed field
