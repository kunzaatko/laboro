## ADDED Requirements

### Requirement: Write service selection SHALL be local-first with web fallback
`ZoteroDriver::write_service` SHALL select one backend per operation, before its first write: the local API when it is reachable, write-capable and authorised, otherwise the authenticated remote service, subject to `[zotero].write_backend`. An operation SHALL NOT switch backend afterwards or retry a failed write through the other backend, and a denied local authorisation SHALL be an error, not a fallback.

#### Scenario: Local API supports writes
- **WHEN** a caller requests a Zotero write operation and the local API is reachable, write-capable and authorised
- **THEN** `ZoteroDriver::write_service` selects the local write service and results report `context.source` as `local-api`

#### Scenario: Zotero is not running
- **WHEN** a caller requests a Zotero write operation with `write_backend = "auto"`, the local API is unreachable and an authenticated remote client exists
- **THEN** `ZoteroDriver::write_service` selects the remote write service and results report `context.source` as `web-api`

#### Scenario: The user denies local authorisation
- **WHEN** the local API is write-capable and the user answers Zotero's authorisation dialog with Deny
- **THEN** the write fails with an error naming the denied authorisation and nothing is written through the web API

#### Scenario: A write fails after selection
- **WHEN** the selected backend rejects a write
- **THEN** the error or conflict is reported from that backend and the write is not retried through the other one

### Requirement: Local write keys SHALL be obtained and stored safely
The system SHALL obtain local API keys through Zotero's authorisation endpoint only when a write needs one or when `laboro zotero authorize` is run, store persistent keys per Zotero server ID in a private file under the cache directory, never log or print them, use single-use keys once without storing them, and re-authorise once after a 401.

#### Scenario: First local write
- **WHEN** no key is stored for the running Zotero instance and a write is requested
- **THEN** Zotero shows its authorisation dialog, and after "Always Allow" the key is stored and the write proceeds

#### Scenario: Authorising ahead of time
- **WHEN** a user runs `laboro zotero authorize`
- **THEN** a key is requested and stored without writing to the library

## REMOVED Requirements

### Requirement: Write service selection SHALL remain remote-only
**Reason**: Zotero 10's local API accepts writes; writes become local-first with web fallback.
**Migration**: Replaced by "Write service selection SHALL be local-first with web fallback"; `[zotero].write_backend = "web"` keeps remote-only writes.

