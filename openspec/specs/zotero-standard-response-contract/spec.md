# Zotero Standard Response Contract Specification

## Purpose

Define consistent reusable standard HTTP response contracts in the Zotero
OpenAPI input without altering endpoint-specific error behavior.

## Requirements

### Requirement: Equivalent standard error responses SHALL reuse canonical components

When an operation's standard error response has the same status, description,
headers, and content contract as a named Zotero response component, the OpenAPI
input SHALL reference that canonical component.

#### Scenario: An operation returns a standard forbidden response
- **WHEN** an operation's forbidden response exactly matches the canonical
  forbidden response contract
- **THEN** the operation references the canonical forbidden response component

### Requirement: Endpoint-specific responses SHALL remain distinct

An operation response that differs from a named standard response component in
description, headers, content, or semantics SHALL remain explicitly modeled for
that operation.

#### Scenario: An error response has endpoint-specific content
- **WHEN** an operation's error response includes content or headers not present
  in the standard component
- **THEN** the OpenAPI input preserves the endpoint-specific response contract
