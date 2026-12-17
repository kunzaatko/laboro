## MODIFIED Requirements

### Requirement: Write service selection SHALL remain remote-only
`ZoteroDriver` SHALL expose a `write_service` method that returns only a write-capable remote-backed service.

The availability of a local Zotero client SHALL NOT change the routing of `write_service`. Only the metadata-translation operations MAY write through the local API, through a separate local write path chosen once before their first write.

#### Scenario: Local client is available during a write request
- **WHEN** a caller requests a Zotero write operation and the local API is also available
- **THEN** `ZoteroDriver::write_service` still selects the remote authenticated write-capable service

#### Scenario: Remote authenticated service is unavailable
- **WHEN** a caller requests a Zotero write operation and no authenticated enabled remote client exists
- **THEN** `ZoteroDriver::write_service` returns an explicit error rather than downgrading to a local write path

#### Scenario: A translation operation writes while Zotero 10 runs
- **WHEN** a metadata-translation operation writes and the local API answers with a server ID and grants a key
- **THEN** its writes go through the local write path and `write_service` is not used for that operation

## ADDED Requirements

### Requirement: The local write path SHALL require a server ID and a local key
The driver SHALL open the local write path only when local writes are enabled and a validated local client exists, and its requests SHALL carry the `Zotero-Server-ID` the local API reports and a local API key.

#### Scenario: Zotero without a server ID
- **WHEN** the local API answers without a `Zotero-Server-ID` header
- **THEN** the local write path is not opened and the operation uses `write_service`

### Requirement: The local authorisation endpoint SHALL be part of the SDK
The OpenAPI input SHALL describe Zotero's local-only `POST /local/authorize` (request `{appName}`, answer `{key, remember}`, `Zotero-Server-ID` header) so that local write keys are requested through the generated SDK and the execution gateway like every other Zotero call. Item data schemas SHALL keep fields they do not declare, so that reads and writes carry every item field.

#### Scenario: A key is requested
- **WHEN** a local write needs a key
- **THEN** it is requested with the generated `authorize_local_writes` operation through the local client's gateway

#### Scenario: A type-specific field is written
- **WHEN** an item with `DOI`, `date` and `publicationTitle` is created or patched through the generated SDK
- **THEN** the request body carries those fields
