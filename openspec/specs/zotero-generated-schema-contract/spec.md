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
