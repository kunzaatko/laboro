## Context

The current MCP server keeps separate `ZoteroReadService` and `ZoteroWriteService` fields on `ZoteroMcpServer` and constructs them directly in `src/mcp_server.rs`. Local code exploration showed that both services already depend on the same generated Zotero client family exposed from `src/integrations.rs`; the real differences are base URL selection, API-key requirements, and read-vs-write semantics. The current implementation therefore duplicates client-owning and library-context responsibilities while still lacking the intended read fallback path: `src/integrations.rs` documents local-primary/web-fallback reads, but `src/zotero_read_service.rs` is currently constructed only from the local client.

rmcp research also showed that the project should keep the MCP router layer concrete and thin. The supported pattern is a concrete handler or router that delegates to shared services, with modular tool routers composed beneath it when the server grows. That makes a shared driver + generic service design a good fit, while putting heavy generics directly in the rmcp macro surface would not.

## Goals / Non-Goals

**Goals:**
- Centralize Zotero interaction configuration and service selection in a reusable `ZoteroDriver` instead of on the MCP root handler.
- Reuse one configurable generated-SDK client wrapper for both local and remote transports; implement its retry policy now and give each client an independently configured rate limiter.
- Unify duplicated service substrate responsibilities behind a generic `ZoteroService<TClient>` without collapsing read and write semantics into one undifferentiated API.
- Make local health validation and remote authentication plus library access explicit in typed client wrappers so service selection is deterministic and testable.
- Consolidate the eight baseline Zotero MCP tools under a dedicated `library_tools` module with one concrete rmcp router.
- Specify transport enablement, health checks, selection-only fallback, logging, and error behavior precisely enough that implementation and later refactors cannot drift.
- Preserve the existing invariants that writes remain web-only, MCP handlers stay thin, and read/write result envelopes remain distinct.

**Non-Goals:**
- Change the public names or request/response envelopes of the existing eight baseline MCP tools beyond the already-specified read `source` behavior.
- Merge semantic retrieval with Zotero-native library tools.
- Introduce async into the domain core or move business logic into rmcp tool methods.
- Replace the generated Zotero client or add new dependencies for dependency injection or state-machine frameworks.
- Generalize every Zotero-backed subsystem to use the same trait surface in this change; the focus is the shared baseline library interaction path.

## Decisions

### Decision: Introduce `ZoteroDriver` as the sole owner of Zotero interaction configuration
`ZoteroDriver` will own the active Zotero configuration, construct local and remote clients, retain library identity, and expose service-selection methods used by the MCP layer and other future Zotero-backed tool modules.

Required responsibilities:
- hold the active `ZoteroConfig`-derived interaction state
- construct and cache only verified typed local and remote clients that are valid for the active configuration
- expose `read_service()` and `write_service()` selectors
- expose shared library identity/context helpers needed by tool-result envelopes

Under this design, `ZoteroMcpServer` no longer owns `read_service` and `write_service` fields directly. It owns one `ZoteroDriver` and delegates all Zotero interaction through it.

Rationale:
- The user explicitly wants the Zotero interaction layer to be reusable beyond the current baseline library tools.
- The existing `mcp_server.rs` field split is too MCP-specific for future Zotero-backed tool families.
- Centralizing selection logic removes duplicated configuration checks and keeps the handler thin.

Alternatives considered:
- Keep selection methods on `ZoteroMcpServer`: rejected because it couples general Zotero interaction policy to one handler type.
- Introduce separate read-driver and write-driver types: rejected because the duplicated configuration and client-ownership concerns would remain.

### Decision: Keep the MCP layer concrete and move generics below it
The `library_tools` module will contain one concrete rmcp router/handler implementation. The MCP surface stays concrete; `ZoteroDriver`, `ZoteroService<TClient>`, and the typed client wrappers carry the abstraction.

Required consequences:
- rmcp `#[tool_router]` or equivalent routing remains on a concrete handler type
- tool methods remain thin adapters that call `driver.read_service()` or `driver.write_service()` and map results to the existing envelopes
- generic parameters do not leak into the public tool surface

Rationale:
- rmcp documentation and ecosystem examples favor concrete handlers that delegate to shared services.
- This preserves straightforward router composition in `library_tools` while keeping the generic architecture internal.

Alternatives considered:
- Put generics directly on the rmcp tool router implementation: rejected because it does not match rmcp’s documented happy path and would complicate composition.

### Decision: Use a generic `ZoteroService<TClient>` with capability-bounded method sets
The system will introduce a generic internal service shell:

```text
ZoteroService<TClient>
```

`ZoteroService<TClient>` owns the shared substrate that is currently duplicated across read and write services:
- typed transport/client wrapper
- library identity
- source labeling (`local-api` / `web-api`)
- generated client access
- shared response/header/version helpers

Its methods are split by transport capability rather than by one flat trait:
- common methods available for all clients: library identity, source, raw generated client access, tool-context helpers
- read methods available only when `TClient` implements the internal read-capable transport trait
- write methods available only when `TClient` implements the internal write-capable transport trait

Rationale:
- Local exploration showed real substrate duplication but also real semantic divergence between read and write behaviors.
- Capability-bounded methods preserve explicit write semantics without duplicating the common service shell.

Alternatives considered:
- One monolithic service trait for all read and write methods: rejected because it hides important semantic differences and weakens type guidance.
- Keep two totally separate services and only extract helpers: rejected because it leaves the driver/service-selection architecture underspecified.

### Decision: Share SDK client policy and represent verified transport state with typed clients
The system will introduce typed client wrappers:

```text
Client                       # shared request execution wrapper around generated SDK
LocalClient<Validated>
RemoteClient<Authenticated>
```

`Client` owns the generated SDK instance and common request-execution policy. Both local and remote typed wrappers reuse this one implementation, while each owns a distinct `Client` instance configured during initialization. A client configuration includes its own `governor` rate limiter and its own retry/backoff policy; until a dedicated application configuration system exists, local and remote defaults are defined in initialization code.

`Client` provides a single execution gateway that receives a request classification and a factory that rebuilds a generated-SDK request for each attempt. It awaits its applicable `governor` limiter before every request attempt, including verification calls. The initial remote policy allows at most four concurrent requests through a per-client concurrency gate and five total attempts with a 250ms base delay, multiplier two, 2s cap, and full jitter. The initial local policy has no general throughput quota but limits dialog-bearing local requests to five per minute with `governor`, with two total attempts, a 100ms base delay, multiplier two, 500ms cap, and full jitter. On remote `Backoff`, it updates a shared remote pause gate even if the triggering response succeeded; on `429`, it updates the selected client's pause gate for valid `Retry-After`, otherwise remote falls back to configured exponential backoff. It retries `GET`/`HEAD`, plus `PUT`/`PATCH`/`DELETE` only when they carry a Zotero version precondition, after transport errors and HTTP `408`, `429`, or `5xx`. It never automatically retries `POST`, unprotected mutations, item creates, or attachment uploads. Services must call this gateway for every outbound Zotero request; direct generated-builder `.send()` and all custom `reqwest` Zotero calls are prohibited. If the generated SDK lacks an operation or field, the OpenAPI input must be updated and the SDK regenerated rather than bypassed. This preserves one SDK request path and prevents duplicated policy loops. This policy is request-execution behavior within one selected backend, not a replacement for driver selection: it never switches from local to remote or vice versa.

The architecture must preserve these invariants:
- local and remote transports are configured independently and may each be disabled
- `LocalClient<Validated>` is constructed only after `GET /{library_type}/{library_id}/items/top?limit=1&format=versions` returns HTTP `200` with a parseable `Last-Modified-Version` from the local API
- `RemoteClient<Authenticated>` is constructed only after `GET /keys/current` validates the API key and the same configured-library versions request returns HTTP `200` with a parseable `Last-Modified-Version` from the web API
- only `LocalClient<Validated>` and `RemoteClient<Authenticated>` are retained as accessible driver clients or used to construct services
- local read service construction requires `LocalClient<Validated>`
- remote write service construction requires `RemoteClient<Authenticated>`
- authenticated remote clients may also satisfy the read-capable transport bound for remote fallback reads
- disabled, invalid, or unconfigured states are excluded during driver construction or service selection, not hidden inside each tool method
- local health-check failure logs an error and remote verification failure logs a warning; neither log exposes credentials
- `governor` is used for independent per-client rate limiters; a local limiter's quota and retry policy are configured separately from a remote limiter's quota and retry policy

Rationale:
- The current code scatters `Option<String>` API-key checks and configuration branching across constructors.
- The user explicitly requested parametric clients whose type determines usable operations.

Alternatives considered:
- Keep runtime booleans/options only: rejected because the whole point of the refactor is to make verified-state invariants explicit and reusable.
- Model every transient startup step as its own state type: rejected for this change as unnecessary complexity.

### Decision: `read_service()` returns a selected read-service facade, not a bare generic service
Because read selection may choose either a local-backed service or a remote-backed service, `ZoteroDriver::read_service()` will return a selected-service facade rather than a single concrete `ZoteroService<_>` type.

The required architectural shape is:

```text
enum SelectedReadService<'a> {
    Local(&'a ZoteroService<LocalClient<Validated>>),
    Remote(&'a ZoteroService<RemoteClient<Authenticated>>),
}
```

`ZoteroDriver::write_service()` returns the remote write-capable service directly:

```text
&ZoteroService<RemoteClient<Authenticated>>
```

Selection rules:
- selection occurs once per read request, before the tool operation executes
- if an enabled `LocalClient<Validated>` exists, `read_service()` returns the local-backed service
- otherwise, if an enabled `RemoteClient<Authenticated>` exists, `read_service()` returns the remote-backed service
- otherwise `read_service()` returns a no-usable-read-backend error that the MCP layer maps to an actionable MCP internal error with no successful result envelope
- an operation-level failure after selection is surfaced from the selected backend; it never triggers client reselection or an alternative-backend retry
- `write_service()` succeeds only when the authenticated remote service exists; local availability never changes write routing

Rationale:
- Rust cannot directly return “either `ZoteroService<LocalClient>` or `ZoteroService<RemoteClient>`” from one method without an enum or trait-object facade.
- The selected-service enum preserves which source was used and keeps routing explicit.

Alternatives considered:
- Trait-object `dyn ReadService`: rejected because the proposal explicitly wants typed clients and generic service composition.
- Perform selection separately inside each read tool: rejected because it duplicates policy and invites drift.

### Decision: Consolidate baseline Zotero MCP tools under `library_tools`
The eight baseline Zotero library tools will live under a dedicated `library_tools` module that owns one concrete rmcp router for baseline library interactions.

Required responsibilities:
- register the five read tools and three write tools already defined by the read/write specs
- delegate all Zotero interaction through `ZoteroDriver`
- keep tool methods thin and preserve existing structured result-envelope contracts

This module may use internal submodules to keep the file layout manageable, but the architectural boundary is one library-tool router/module rather than separate public read-tool and write-tool MCP modules.

Rationale:
- The user wants the baseline tools that only interact with the Zotero library gathered under one tool router.
- rmcp research supports one concrete router composed from internal modules as the tool surface grows.

Alternatives considered:
- Preserve separate read-tools and write-tools MCP modules: rejected because it keeps the baseline library surface more fragmented than necessary.

### Decision: Explicitly support remote fallback for read tools
The architecture will now make the intended read routing explicit:
- enabled local API is preferred only after its library-version health check creates `LocalClient<Validated>`
- enabled remote API is the fallback only after key validation and configured-library version verification creates `RemoteClient<Authenticated>`
- an enabled local validation failure logs an error and permits remote selection; an enabled remote verification failure logs a warning and preserves validated local reads
- no backend retry occurs after a selected operation fails
- read-tool results continue to surface the actual `context.source`

This is a deliberate behavior clarification, not an implementation detail. The existing `zotero-read-tools` capability must therefore be updated.

Rationale:
- The current code and architecture text disagree on whether remote read fallback exists.
- The driver-based selection layer is the right place to make the behavior precise and testable.

Alternatives considered:
- Preserve local-only reads: rejected because it leaves the documented fallback intent unrealized and limits future Zotero-backed tool reuse.

## Risks / Trade-offs

- [Generic service substrate could accidentally blur read and write semantics] → Keep capability-bounded methods, separate read and write result types, and remote-only write routing as explicit invariants.
- [Typed client state can become overengineered] → Limit the initial state model to the states needed for available local reads and authenticated remote reads/writes.
- [Driver construction may become a new failure concentration point] → Keep transport enablement, verification outcomes, and service-selection errors explicit; retain usable clients when the other backend fails; map no-usable-read-backend once at the MCP boundary.
- [Shared request-execution policy may accidentally mask backend-selection behavior] → Retries and rate-limit waits remain inside the selected `Client`; they must not reselect or switch between local and remote backends.
- [Generated SDK lacks fields currently handled through custom raw HTTP] → Update the OpenAPI input and regenerate the SDK; prohibit custom HTTP Zotero calls and verify all service operations use the SDK execution gateway.
- [Retrying unsafe mutations could duplicate Zotero data] → Restrict automatic retries to safe/idempotent operations; never retry item creates or attachment uploads without a future explicit idempotency contract.
- [Different backend defaults could drift] → Keep both per-client policies in the shared `Client` configuration type and cover initialization defaults with focused tests until a proper configuration system replaces them.
- [Remote read fallback changes observed behavior when local is unavailable] → Capture the change in the read-tool spec and cover it with dedicated routing tests.
- [Single `library_tools` boundary can become a large module] → Permit internal submodules while preserving one public tool-router boundary.

## Migration Plan

1. Add a new `zotero-library-driver` capability spec that fixes the internal architecture contract for the shared driver, typed clients, generic service shell, and `library_tools` router.
2. Add a delta to `zotero-read-tools` that specifies local-first read routing with authenticated remote fallback and explicit error behavior when no usable read path exists.
3. Refactor `src/mcp_server.rs` so it owns a `ZoteroDriver` rather than direct read/write service fields.
4. Add `governor`; introduce the shared configurable `Client` with separate local/remote initialization defaults, rate-limit enforcement, safe/idempotent retry behavior, and health/auth verification; then introduce `ZoteroService<TClient>` and typed client wrappers and port the existing read/write logic onto the new substrate without changing write-tool contracts.
5. Move baseline MCP tool wiring into the `library_tools` module and retain thin rmcp adapter methods.
6. Add focused tests for separate client-policy defaults, rate-limit isolation, generated-SDK request gateway coverage, safe retry/backoff behavior, non-idempotent no-retry behavior, transport enablement, health/auth verification, log levels, driver construction, one-time read-service selection, source reporting, remote fallback, no-reselection after operation errors, and remote-only write routing.

Rollback remains straightforward because the change is internal architecture plus one explicitly specified read-routing behavior change; reverting to the prior service ownership model does not require data migration.

## Open Questions

- None. The selected architecture fixes the common client ownership, verification protocol, enablement matrix, one-time selection behavior, logging, and MCP error boundary so implementation can proceed without revisiting the design shape.
