## Context

See proposal.md for motivation. `build.rs` passes
`openapi/zotero-web-api.json` directly to Progenitor. The input has reusable
parameter components, but affected item and tag operations still inline
equivalent enum schemas. Progenitor has no documented switch that globally
deduplicates structurally equal inline schemas.

## Goals / Non-Goals

**Goals:**
- Make approved shared API concepts explicit, named OpenAPI schemas.
- Prove the generated client exposes one nominal type per approved concept
  before migrating all affected service calls.
- Keep generated SDK types contained inside the existing internal `zotero`
  boundary.

**Non-Goals:**
- Automatically discover or hoist all structurally identical schemas.
- Merge semantically distinct identifiers, filters, query modes, or version
  protocol roles merely because their JSON shapes match.
- Introduce an application-defined replacement type, generated-code
  postprocessing, new dependencies, or an MCP wire-contract change.
- Reuse standard error responses; that is isolated in the companion
  `reuse-zotero-standard-responses` change.

## Decisions

### Decision: Share concepts through named schemas, then parameters

Each approved concept SHALL have one schema in `components.schemas`. Its
corresponding `components.parameters` entry SHALL use a schema `$ref`, and
operations SHALL use a parameter `$ref`. The initial set is `LibraryType`,
`OutputFormat`, `SortField`, `SortDirection`, `ItemSearchMode`,
`IncludeTrashed`, and `Linkwrap`.

Rationale: named schemas are Progenitor's documented reusable-type input,
whereas reusable parameters containing inline schemas may still produce
operation-local nominal types.

Alternatives considered:
- A build-time structural normalizer is rejected because equal wire shapes do
  not necessarily represent one Zotero concept.
- Mapping to hand-written Rust types with Progenitor replacement/conversion is
  rejected because the OpenAPI specification itself should be authoritative.

### Decision: Keep similar but distinct concepts separate

Collection, item, and saved-search keys remain distinct despite the same key
regex. Item and tag query modes remain distinct because they apply to distinct
search targets. Version query/header roles remain separate because requiredness,
defaults, and HTTP semantics differ.

### Decision: Gate broad migration on generated-output evidence

The first implementation task changes `LibraryType` through the complete
schema-to-parameter-to-operation reference chain, regenerates the client, and
proves representative operation builders accept the same generated type. If
Progenitor does not retain the canonical nominal type, implementation stops and
the design must be revisited rather than adding a generator postprocessor.

### Decision: Preserve the bounded Zotero module

Only code inside `src/zotero/` may name the generated types. Existing concrete
Zotero contracts remain the consumer-facing boundary; this change removes
internal per-operation conversion friction only.

### Decision: Resolve the `LibraryType` naming collision via `LibraryObjectType`

A canonical schema literally named `LibraryType` collides with the existing
generated enum Progenitor derives from `Library.properties.type`
(`user`/`group`). The two carry genuinely different wire values and must stay
distinct types. Per user decision (2026-08-18), the path-parameter wire values
(`users`/`groups`) are canonical for the shared library-type concept, so the
canonical schema keeps the name `LibraryType`. The `Library.type` discriminator
enum is extracted into a new named schema `LibraryObjectType` (enum
`user`/`group`) and `Library.properties.type` references it, freeing the
`LibraryType` name. Verified: regenerated client emits exactly one
`enum LibraryType { Users, Groups }` reused across operations; the ~40
operation-specific `*LibraryType` enums are gone.

## Risks / Trade-offs

- [Progenitor does not expose a canonical type through parameter references] →
  validate `LibraryType` first and halt before the remaining six concepts.
- [An inline parameter differs subtly from its component] → compare name,
  location, requiredness, default, description, and enum values before
  replacement; preserve endpoint-specific definitions when any contract differs.
- [Generated signatures change across many service calls] → use compiler errors
  and focused unit tests to enumerate and update affected paths.
- [OpenAPI cleanup exceeds type-dedup scope] → defer response reuse and all
  low-confidence wrappers to their own changes.

## Migration Plan

1. Add the canonical schemas and update the existing parameter components.
2. Migrate `LibraryType` references and regenerate; verify canonical type reuse.
3. Migrate the remaining approved parameter concepts in small groups.
4. Update internal generated-client adapters and focused tests.
5. Roll back by restoring the prior OpenAPI references and regenerating; no
   persisted data or external API migration is involved.
