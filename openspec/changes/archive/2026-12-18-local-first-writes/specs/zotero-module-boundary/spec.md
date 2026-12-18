## MODIFIED Requirements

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
