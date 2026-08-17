## Why

The current Zotero MCP baseline tools split read and write behavior across separate services that duplicate client ownership, library identity handling, and MCP-to-service plumbing even though both paths sit on the same generated Zotero API substrate. The implementation also leaves read-source fallback underspecified: architecture notes mention remote fallback when the local API is unavailable, but the current read service is wired only to the local client.

## What Changes

- Introduce a shared Zotero interaction architecture centered on a `ZoteroDriver` that owns Zotero interaction configuration, constructs verified typed clients, and exposes `read_service` and `write_service` selection methods for MCP handlers and future Zotero-backed tools.
- Introduce one configurable shared client wrapper around the generated Zotero SDK. It owns the implemented retry policy and composes a rate limiter; each local and remote client receives its own transport-policy configuration during initialization, pending a dedicated application configuration system.
- Route every Zotero API call through the generated SDK; this change does not permit custom raw HTTP Zotero requests.
- Introduce a generic `ZoteroService<TClient>` internal service shell that unifies shared library context, source tagging, response-context helpers, and generated-client access while preserving distinct read and write method surfaces.
- Add typed local and remote client wrappers so local validation and remote authentication/library access are explicit preconditions instead of scattered optional configuration checks. Local and remote transports can be enabled or disabled independently.
- Consolidate the baseline Zotero MCP tools under a dedicated `library_tools` module with one concrete rmcp tool router that delegates to `ZoteroDriver` instead of owning separate read/write services directly.
- Specify local-first read routing with authenticated remote fallback, selection only once per request, and explicit internal-error behavior when neither usable path is available.

## Capabilities

### New Capabilities
- `zotero-library-driver`: Internal Zotero interaction architecture covering `ZoteroDriver`, generic service composition, typed clients, and the `library_tools` MCP router boundary.

### Modified Capabilities
- `zotero-read-tools`: Read routing changes from local-only service construction to explicit local-first selection with authenticated remote fallback, while preserving structured source context in tool results.

## Impact

- Affected code: `src/mcp_server.rs`, `src/zotero_read_service.rs`, `src/zotero_write_service.rs`, `src/integrations.rs`, and new shared architecture modules for the driver, shared configurable SDK wrapper, typed clients, generic service, and `library_tools` router.
- Affected behavior: local/remote transport enablement, startup health checks, read-tool routing, and startup/service-selection behavior when either backend is unavailable.
- Affected architecture: MCP handler ownership shifts from direct service fields to a shared `ZoteroDriver`; baseline tool routing is consolidated under a single concrete rmcp router/module.
- External dependencies: `governor` is required to provide configured per-client rate limiting. rmcp remains the MCP framework and the generated Zotero client remains the HTTP substrate.
