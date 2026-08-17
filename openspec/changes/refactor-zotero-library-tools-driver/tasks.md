## 1. Driver and client architecture

- [x] 1.1 Add `governor` with documented justification and introduce the shared configurable `Client` wrapper around the generated Zotero SDK. Make it the single owner of request execution, rate-limit enforcement, and retry/backoff behavior used by local and remote wrappers.
- [x] 1.2 Update the OpenAPI input and regenerate the SDK for every currently required operation or field absent from generated types; remove all custom raw HTTP Zotero calls.
- [x] 1.3 Route every generated-SDK request through the `Client` request-execution gateway using rebuildable request factories; remove direct generated-builder `.send()` calls from services.
- [x] 1.4 Define separate local and remote `Client` policy defaults in initialization code: remote uses a four-request concurrency gate and five total attempts (250ms base, multiplier two, 2s cap, full jitter); local has no general throughput quota but uses `governor` to limit dialog-bearing requests to five per minute and allows two total attempts (100ms base, multiplier two, 500ms cap, full jitter). Add per-client shared pause gates for Zotero `Backoff`/`Retry-After`; keep policies independently configurable pending a dedicated application configuration system.
- [x] 1.5 Add independently configurable local and remote transport enablement and introduce `ZoteroDriver`, which owns configuration, library identity, verified typed clients, and reusable service instances.
- [x] 1.6 Introduce `LocalClient<Validated>` only after local `GET /{library_type}/{library_id}/items/top?limit=1&format=versions` returns HTTP 200 with a parseable `Last-Modified-Version`; introduce `RemoteClient<Authenticated>` only after remote `GET /keys/current` and the configured-library versions request both meet their specified success conditions. Log local verification failures at error level and remote verification failures at warning level without logging credentials.
- [x] 1.7 Introduce the generic `ZoteroService<TClient>` shell with shared context/client helpers and capability-bounded read/write method surfaces.

## 2. Read and write service migration

- [x] 2.1 Migrate the existing read logic onto the new generic service substrate without changing the existing read tool request/response envelopes.
- [x] 2.2 Migrate the existing write logic onto the new generic service substrate while preserving remote-only routing, optimistic concurrency, and per-operation write outcomes.
- [x] 2.3 Implement `ZoteroDriver::read_service` one-time local-first selection: validated enabled local, otherwise authenticated enabled remote, otherwise a no-usable-read-backend error mapped at MCP boundary to an actionable internal error without a successful envelope.
- [x] 2.4 Implement `ZoteroDriver::write_service` as remote-only selection with explicit configuration/authentication errors.

## 3. MCP routing consolidation

- [ ] 3.1 Refactor `ZoteroMcpServer` to own a `ZoteroDriver` instead of direct read/write service fields.
- [ ] 3.2 Create the `library_tools` module and move the eight baseline Zotero MCP tools behind one concrete rmcp router boundary.
- [ ] 3.3 Update tool handlers to delegate through `ZoteroDriver` and preserve the existing structured result envelopes and source tagging.

## 4. Verification

- [ ] 4.1 Add unit tests proving every service request uses the generated SDK through the execution gateway, plus targeted tests for regenerated operations/fields that replace current custom raw HTTP calls.
- [ ] 4.2 Add unit tests for exact remote/local policy defaults and isolation, Zotero `Backoff` pauses after successful remote responses, `Retry-After` pauses after 429 responses, retries for GET/HEAD and version-preconditioned PUT/PATCH/DELETE on transport/408/429/5xx failures, and no automatic retries for POST, unprotected mutations, item creates, or attachment uploads.
- [ ] 4.3 Add unit tests for typed client construction: local health-check success/failure, remote key-validation success/failure, configured-library access success/failure, and invalid-state rejection.
- [ ] 4.4 Add unit tests for independently enabled/disabled transports and for `ZoteroDriver` read-service selection: validated-local preference, remote fallback after local validation failure, validated local retained after remote verification failure, and no-backend failure.
- [ ] 4.5 Add tests that capture required verification logs: enabled local failure is an error, enabled remote failure is a warning, and neither includes the API key.
- [ ] 4.6 Add unit tests for remote-only write-service selection and error behavior when authenticated enabled remote access is unavailable.
- [ ] 4.7 Update MCP/router-level tests to cover `library_tools` routing, correct `context.source` values for local and remote-backed reads, no internal-error envelope when no backend is usable, and no alternate-backend retry after a selected operation error.
- [ ] 4.8 Run the project quality gates required by the repository once implementation is complete.
