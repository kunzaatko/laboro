# zotero-library-driver Specification

## Purpose
Define the shared driver through which every Zotero read and write goes: client construction from configuration, explicit selection between the local and web APIs, the local write path, and batched reads for indexing selections.

## Requirements

### Requirement: Zotero interaction SHALL be owned by a shared driver
The system SHALL centralize Zotero interaction policy, configuration-derived client construction, and service selection in a shared `ZoteroDriver` rather than on the MCP root handler or individual tool modules.

`ZoteroDriver` SHALL own the active Zotero interaction configuration, the active library identity, and the reusable services needed by baseline library tools and future Zotero-backed tool families.

#### Scenario: MCP server initializes Zotero interaction
- **WHEN** the MCP server is configured for an active Zotero library
- **THEN** it constructs one `ZoteroDriver` for that configuration instead of storing separate read and write services directly on the root handler

#### Scenario: Future Zotero-backed tools need shared access
- **WHEN** a non-library tool later needs Zotero interaction under the same configured library
- **THEN** it obtains that interaction through `ZoteroDriver` rather than reimplementing client construction or routing rules

### Requirement: Library tools SHALL route through one concrete MCP router module
The baseline Zotero tools that interact only with the configured Zotero library SHALL be exposed through a dedicated `library_tools` module with one concrete rmcp tool router boundary.

The `library_tools` boundary SHALL register the five read tools and three write tools defined by the Zotero read/write capabilities and SHALL delegate all Zotero interaction through `ZoteroDriver`.

#### Scenario: Baseline library tool is invoked
- **WHEN** a caller invokes any of the eight baseline Zotero library tools
- **THEN** the rmcp tool method is resolved from the `library_tools` router boundary and delegates to `ZoteroDriver` rather than owning its own client-selection logic

#### Scenario: Module internals need to stay maintainable
- **WHEN** the baseline library tool implementation grows beyond one source file
- **THEN** the system MAY use internal submodules while preserving one public `library_tools` router boundary for the baseline Zotero tool surface

### Requirement: Shared Zotero services SHALL use a generic client-backed service shell
The system SHALL implement the shared Zotero interaction substrate as a generic `ZoteroService<TClient>` whose type parameter determines the transport capabilities available to that service instance.

`ZoteroService<TClient>` SHALL provide common library-context and generated-client access for all service instances, and it SHALL expose read methods only for read-capable clients and write methods only for write-capable clients.

#### Scenario: Service is backed by a read-capable client
- **WHEN** a `ZoteroService<TClient>` instance is constructed with a read-capable client type
- **THEN** that service instance exposes the shared read-method surface required by the Zotero read tools

#### Scenario: Service is backed by a write-capable client
- **WHEN** a `ZoteroService<TClient>` instance is constructed with a write-capable client type
- **THEN** that service instance exposes the shared write-method surface required by the Zotero write tools without making write capability available on local-only clients

### Requirement: Zotero clients SHALL encode usable state in their types
The system SHALL wrap local and remote Zotero transports in parametric client types whose type parameters encode the validated state required for the operations they support.

At minimum, the architecture SHALL distinguish `LocalClient<Validated>`, which permits local reads, and `RemoteClient<Authenticated>`, which permits remote reads and writes. Only these verified client states SHALL be retained as accessible clients by `ZoteroDriver` or used to construct read- or write-capable services.

The local and remote transports SHALL each have an independent configuration enablement setting. A disabled transport SHALL not be constructed, health-checked, selected, or used as a fallback path.

`LocalClient<Validated>` SHALL be constructed only after an enabled local transport successfully completes a local library-version health check: `GET /{library_type}/{library_id}/items/top?limit=1&format=versions` against the local API base URL. The check SHALL succeed only on HTTP `200` with a parseable `Last-Modified-Version` response header.

`RemoteClient<Authenticated>` SHALL be constructed only after an enabled remote transport successfully completes both: (1) `GET /keys/current` with the configured `Zotero-API-Key`, returning HTTP `200`, and (2) `GET /{library_type}/{library_id}/items/top?limit=1&format=versions` with that key, returning HTTP `200` and a parseable `Last-Modified-Version` response header. The first check proves credential validity; the second proves access to the configured library. A remote transport without an API key SHALL fail authentication and SHALL NOT become authenticated.

Both transports SHALL use one shared configurable `Client` wrapper around the generated Zotero SDK. `Client` SHALL own the generated SDK instance, common request execution, retry behavior, and rate-limit enforcement. It SHALL construct one independent limiter per client instance from that instance's initialization-time transport-policy configuration; local and remote clients MAY use different configurations. The initial implementation SHALL define those separate defaults in initialization code until a dedicated application configuration system is introduced.

All Zotero API calls, including health checks, reads, writes, and attachment workflows, SHALL be made through the generated SDK. Services and `Client` SHALL NOT construct or send custom raw HTTP Zotero requests. If a required Zotero operation or field is absent from the generated SDK, implementation SHALL update the OpenAPI input and regenerate the SDK before using that operation; it SHALL NOT bypass the SDK.

`Client` SHALL use the `governor` crate for configured per-client request rate limiting. It SHALL expose one request-execution gateway that accepts a request classification and a factory for rebuilding a generated-SDK request on every attempt. The gateway SHALL await permission from its applicable per-client limiter before every outbound request attempt, including health checks. A limiter wait SHALL remain within the selected client and SHALL NOT cause a backend change.

The initial remote policy SHALL permit no more than four concurrent web API requests, matching Zotero guidance, using a per-remote-client concurrency gate, and SHALL allow at most five total attempts using a 250-millisecond base delay, multiplier two, two-second cap, and full jitter. The initial local policy SHALL impose no general throughput quota because the local API does not rate-limit ordinary requests; it SHALL nevertheless classify and limit dialog-bearing local requests to five per minute with `governor`, and SHALL allow at most two total attempts using a 100-millisecond base delay, multiplier two, 500-millisecond cap, and full jitter. Both policies SHALL remain independently configurable through initialization code until a dedicated application configuration system is introduced.

On any response carrying Zotero's `Backoff` header, the selected remote client SHALL update a shared per-client pause gate that prevents new remote requests for at least the indicated number of seconds, including when the triggering response succeeded. On an HTTP `429`, either client SHALL update its own pause gate to prevent new requests for at least the valid `Retry-After` duration when supplied. A remote `429` without a valid `Retry-After` SHALL use its configured exponential-backoff delay. These server-directed pauses apply to the client instance that received the response and SHALL NOT affect the other backend.

`Client` SHALL retry only safe or idempotent requests after transient transport errors and HTTP `408`, `429`, or `5xx` responses. `GET` and `HEAD` are retryable. `PUT`, `PATCH`, and `DELETE` are retryable only when the operation includes a Zotero version precondition. Retry timing SHALL use the selected client's configured capped exponential backoff with full jitter and SHALL honor a valid `Retry-After` response header when present. `Client` SHALL NOT automatically retry `POST` operations, including item creates and attachment uploads, unless a future change defines an explicit Zotero-supported idempotency contract for that operation. Retrying SHALL remain within the selected client and SHALL NOT cause a backend change.

All outbound Zotero API requests SHALL execute through this gateway. Services SHALL provide a fresh generated-SDK request factory to the gateway rather than invoking generated builder `.send()` directly. This makes every retry reconstruct its request and centralizes transport policy without duplicating rate-limit or retry loops across services.

Local and remote typed wrappers SHALL differ only by transport-specific configuration, verification state, and capabilities; they SHALL NOT duplicate generated-client, retry-policy, or rate-limiter ownership.

#### Scenario: Remote client lacks authenticated state
- **WHEN** the system has not successfully completed API-key validation and configured-library version checks for an enabled remote transport
- **THEN** write-capable Zotero services SHALL NOT be constructed from that client

#### Scenario: Local client availability has not been validated
- **WHEN** an enabled local transport has not successfully completed its local library-version health check
- **THEN** a local read-capable Zotero service SHALL NOT be selected for library-tool reads

#### Scenario: Local transport is disabled
- **WHEN** local transport is disabled in the active Zotero configuration
- **THEN** the driver SHALL not construct or health-check a local client and SHALL consider only an authenticated enabled remote client for reads

#### Scenario: Remote transport is disabled
- **WHEN** remote transport is disabled in the active Zotero configuration
- **THEN** the driver SHALL not construct or authenticate a remote client, SHALL retain a validated local read service when present, and SHALL make remote writes unavailable

#### Scenario: Shared client policy is configured
- **WHEN** the driver constructs local and remote client wrappers for an active configuration
- **THEN** both wrappers SHALL reuse the shared `Client` implementation while each has an independent `governor` limiter and initialization-time retry/rate-limit configuration

#### Scenario: Safe request receives a transient response
- **WHEN** a selected client sends a safe or idempotent request and it receives a transport failure, HTTP `408`, HTTP `429`, or an HTTP `5xx` response
- **THEN** that client SHALL retry according to its configured capped exponential-backoff policy, with jitter and valid `Retry-After` honored, without selecting another backend

#### Scenario: Non-idempotent request fails transiently
- **WHEN** a selected client sends a non-idempotent item-create or attachment-upload request and it receives a transient failure
- **THEN** it SHALL surface the failure without automatically retrying the request or selecting another backend

#### Scenario: Version-preconditioned mutation fails transiently
- **WHEN** a selected client sends a `PUT`, `PATCH`, or `DELETE` request with a Zotero version precondition and it receives a retryable transient failure
- **THEN** it MAY retry the request according to that client's configured attempt limit and backoff policy without selecting another backend

#### Scenario: Unprotected mutation fails transiently
- **WHEN** a selected client sends a `PUT`, `PATCH`, or `DELETE` request without a Zotero version precondition and it receives a transient failure
- **THEN** it SHALL surface the failure without automatically retrying the request or selecting another backend

#### Scenario: A request is rate limited locally
- **WHEN** a selected client has exhausted its own configured rate-limit quota
- **THEN** it SHALL await its own `governor` limiter before sending the request and SHALL NOT consume, wait on, or reconfigure the other backend's limiter

#### Scenario: Remote API returns a Backoff header
- **WHEN** a remote API response includes a valid Zotero `Backoff` header
- **THEN** the remote client SHALL pause new remote requests for at least that duration even if the triggering response was successful, without pausing local requests

#### Scenario: Local dialog request is rate limited
- **WHEN** the client is about to send a local request classified as dialog-bearing
- **THEN** it SHALL enforce the local five-per-minute dialog-request quota before sending it

#### Scenario: A service invokes a generated request
- **WHEN** a service invokes a generated-SDK request builder
- **THEN** it SHALL submit a factory for that generated request to the owning `Client` gateway and SHALL NOT call the builder's `.send()` directly

#### Scenario: Generated SDK lacks a required operation or field
- **WHEN** an implementation requires a Zotero operation or field that is absent from the generated SDK
- **THEN** it SHALL update the OpenAPI input and regenerate the SDK before implementing the call and SHALL NOT introduce a custom raw HTTP request

### Requirement: Read service selection SHALL be explicit and reusable
`ZoteroDriver` SHALL expose a `read_service` selection method that implements one shared policy for all Zotero-backed read workflows.

That policy SHALL select a backend once per request: it SHALL prefer a validated enabled local read service, otherwise select an authenticated enabled remote read service, and otherwise fail explicitly when neither usable read path exists. Tool execution SHALL NOT change the selected backend or retry the operation through another backend after an operation-level error.

When an enabled local transport fails its health check, the driver initialization path SHALL log an error and continue evaluating the enabled remote transport. When an enabled remote transport fails either authentication check, the driver initialization path SHALL log a warning and retain a validated local read service when one exists. The logging SHALL identify the backend and failed verification stage without exposing the API key.

#### Scenario: Local read path is usable
- **WHEN** `ZoteroDriver` selects a read service and the validated local client is available
- **THEN** it returns the local-backed read service

#### Scenario: Local path is unavailable but authenticated remote path exists
- **WHEN** `ZoteroDriver` selects a read service and no validated enabled local client exists while an authenticated enabled remote client is available
- **THEN** it returns the remote-backed read service instead of failing or duplicating selection logic in the caller

#### Scenario: No usable read path exists
- **WHEN** `ZoteroDriver` selects a read service and neither a validated enabled local client nor an authenticated enabled remote client is usable
- **THEN** it SHALL return a no-usable-read-backend error and the MCP layer SHALL map it to an actionable MCP internal error without returning a successful structured tool-result envelope

#### Scenario: Selected backend request fails
- **WHEN** a read service has selected a local or remote backend and the resulting read operation fails
- **THEN** the MCP layer SHALL surface that operation error from the selected backend and SHALL NOT retry the operation through the other backend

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

### Requirement: Whole-library selection SHALL use one listing walk
Target selection with `--all` (`index extract|sync|rebuild|status`, `item list`) SHALL take every parent and its child attachments from one walk of the library's item listing, without per-parent children listings.

#### Scenario: Whole library from the local API
- **WHEN** `index status --all` runs against the local API
- **THEN** Zotero receives one item-listing request for the library and no per-item item or children requests

### Requirement: Collection selection SHALL use collection listings
Target selection with `--collection` SHALL derive the subcollection tree from one collection listing and SHALL take members and their child attachments from each reached collection's item listing, without per-member reads.

#### Scenario: Collection with subcollections
- **WHEN** `--collection` selects a collection with two subcollections
- **THEN** Zotero receives one collection listing and one item listing per reached collection, and no per-item reads

### Requirement: Item keys SHALL be read in batches
Item keys, and the parents of attachment keys, SHALL be read with `itemKey` in batches of at most 50. Keys missing locally SHALL be read from the web API when it is configured. Per-parent children listings SHALL be used only for parents whose attachments no listing returned.

#### Scenario: Many item keys on the web API
- **WHEN** `item list --item` names 120 item keys and the web API serves the reads
- **THEN** the items are read in three `itemKey` requests

#### Scenario: A key missing locally
- **WHEN** one of several item keys is absent from the local library and the web API is configured
- **THEN** only that key is read from the web API, and a key absent from both is reported as not found

### Requirement: Batching SHALL NOT change selection
Batched reads SHALL select the same targets, apply the same validation (server identity, envelope, parent and pinned-attachment checks) and classify errors the same way as per-item reads.

#### Scenario: Same plan
- **WHEN** `index sync --all --dry-run` runs before and after batching on an unchanged library
- **THEN** both plans list the same attachments with the same statuses

### Requirement: Local listings SHALL be unpaged
Listings from the local API SHALL be requested without a page limit and SHALL continue from the returned count while `Total-Results` reports more objects. Listings from the web API SHALL use pages of 100.

#### Scenario: Large local library
- **WHEN** the local library holds 5,000 items and `index status --all` runs
- **THEN** the library is listed in one request

### Requirement: Write service selection SHALL be local-first with web fallback
`ZoteroDriver::write_service` SHALL select one backend per operation, before its first write: the local API when it is reachable, write-capable and authorised, otherwise the authenticated remote service, subject to the command-line `--write-backend` override, else `[zotero].write_backend`. An operation SHALL NOT switch backend afterwards or retry a failed write through the other backend, and a denied local authorisation SHALL be an error, not a fallback.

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

### Requirement: Server-directed pauses SHALL apply to every response
The remote client SHALL read Zotero's `Backoff` and `Retry-After` headers from every response, including statuses the OpenAPI document does not declare for the operation, and apply them to its pause gate and retry delay. A `Retry-After` longer than 10 minutes SHALL fail the request with the time to wait instead of sleeping.

#### Scenario: An undeclared 429
- **WHEN** a web API request is answered `429` with `Retry-After: 30` and the operation declares no `429` response
- **THEN** the client pauses new web requests for at least 30 seconds and retries the request only after that pause

### Requirement: Rate-limited creates SHALL be retried with a write token
Item, collection and attachment creates SHALL carry a `Zotero-Write-Token` and SHALL be retried, within the client's attempt limit, after `429`, or `503` with `Retry-After`. A `412` answering a repeated token SHALL be reported as already written, with guidance to re-read. Creates SHALL NOT be retried after transport errors.

#### Scenario: A batch create is rate limited
- **WHEN** a create of 50 items is answered `429` with `Retry-After: 5`
- **THEN** the client waits at least 5 seconds and sends the same request with the same write token once more
