# Zotero Write Tools Specification

## Purpose

Define the MCP write tools for Zotero metadata-edit operations routed through
the web API (not the local API), including optimistic concurrency controls,
partial-update semantics, structured conflict responses, and the
self-sustained write-fixture test infrastructure that validates end-to-end
write behavior.

Writes always use the Zotero web API even when the local API is reachable.

## Requirements

### Requirement: Metadata edits SHALL use the Zotero web API
The system SHALL route metadata-edit operations through the Zotero web API rather than the local Zotero API.

#### Scenario: Caller updates an item field
- **WHEN** a caller submits a metadata edit request
- **THEN** the MCP performs the update against the Zotero web API

#### Scenario: Local API is available but write is requested
- **WHEN** the local Zotero API is reachable and a caller requests a metadata edit
- **THEN** the MCP still selects the web API write path

### Requirement: Metadata edits SHALL support optimistic concurrency controls
The system SHALL expose the write-precondition information required to perform safe Zotero updates, including version mismatch behavior.

#### Scenario: Caller supplies an expected version for an update
- **WHEN** the caller includes the required write precondition for a metadata edit
- **THEN** the MCP forwards that precondition and reports the resulting updated version information on success

#### Scenario: Version mismatch occurs during an update
- **WHEN** the Zotero web API rejects an update because the target changed since the supplied version
- **THEN** the MCP returns a structured conflict response that indicates the update must be retried with fresh version information

### Requirement: Partial-update semantics SHALL be first-class
The system SHALL provide a partial metadata update flow that modifies only the fields explicitly supplied by the caller.

#### Scenario: Partial update modifies one field
- **WHEN** a caller requests a partial metadata update for a subset of fields
- **THEN** the MCP updates only those fields and does not require the caller to resend the entire item representation

### Requirement: Write-path integration validation SHALL be supported after the core write phase
The implementation SHALL support integration tests for the write-path behavior through self-sustained fixtures created by the dedicated tests workspace member so optimistic concurrency, partial updates, and conflict handling can be verified through real end-to-end write operations.

#### Scenario: Run write-tagged integration tests
- **WHEN** the write-side Zotero core implementation is complete
- **THEN** the project can run write-focused integration tests through the chosen nextest-based integration suite and a corresponding `just` recipe against isolated write fixtures that are created during the test run

### Requirement: Write integration fixtures SHALL be self-sustained
The implementation SHALL ensure that write integration tests create the collections and items they mutate instead of relying on a shared pre-seeded mutable collection.

#### Scenario: Write test prepares its own collection
- **WHEN** a write integration test begins
- **THEN** it creates the collection and items needed for that test or test run before asserting write behavior

### Requirement: Write-fixture cleanup SHALL use a guard with explicit cleanup and RAII fallback
The implementation SHALL manage write-test fixtures through a guard that supports explicit cleanup and best-effort drop-time cleanup.

#### Scenario: Write test completes normally
- **WHEN** a write integration test finishes after creating remote fixtures
- **THEN** it awaits explicit guard cleanup so remote teardown failures surface as test failures

#### Scenario: Write test exits unexpectedly
- **WHEN** a write integration test aborts after creating remote fixtures but before explicit cleanup runs
- **THEN** the guard attempts best-effort cleanup during drop so leaked fixtures are minimized

### Requirement: Unit tests for generated Zotero clients SHALL use Progenitor-generated HTTP mocks where practical
The implementation SHALL use Progenitor-generated `httpmock` helpers for unit tests that need schema-aligned HTTP behavior without a live Zotero server where those helpers provide the needed coverage.

#### Scenario: Client-level unit test validates error mapping or request behavior
- **WHEN** a unit test needs to exercise generated Zotero client interactions without live HTTP
- **THEN** the test may use Progenitor-generated `httpmock` helpers from build output instead of hand-written HTTP fixtures
