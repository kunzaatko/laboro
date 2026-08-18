## Context

See proposal.md for motivation. The Zotero OpenAPI input already defines common
status-only responses in `components.responses`, including `BadRequest`,
`Forbidden`, `NotFound`, `Conflict`, `PreconditionFailed`, and
`PreconditionRequired`. Equivalent inline declarations occur across many
operations. The companion `deduplicate-zotero-generated-schema-types` change
addresses parameter type identity and is a prerequisite for deciding whether to
apply this response-cleanup change.

## Goals / Non-Goals

**Goals:**
- Reuse existing standard response components only where their complete HTTP
  contract matches the operation response.
- Demonstrate that generated-client response handling and internal error mapping
  retain their current observable behavior.

**Non-Goals:**
- Change status codes, error payloads, retry semantics, or MCP conflict output.
- Merge response declarations that have endpoint-specific content, headers, or
  descriptions.
- Add response bodies or invent a universal generated error model.

## Decisions

### Decision: Reuse only complete response-contract matches

An inline response is replaced only when its status, description, headers, and
content match an existing component. A matching status code alone is
insufficient.

Rationale: HTTP status is not a complete API contract, and endpoint-specific
headers or content must remain accurately modeled.

### Decision: Implement after canonical parameter-schema evaluation

This change remains separately reviewable and shall be applied only after the
shared-schema change is completed or explicitly declined.

Rationale: this keeps response cleanup from obscuring the generated-type
deduplication experiment and reduces generated-diff review risk.

### Decision: Preserve the Zotero bounded error boundary

Any generated response-shape changes are adapted inside `src/zotero/`; external
MCP and indexing consumers continue to receive existing concrete domain errors.

## Risks / Trade-offs

- [A response has omitted or subtle endpoint-specific metadata] → compare the
  entire response object before substitution and retain inline form on doubt.
- [Progenitor changes generated response/error types] → compile and run focused
  error-mapping tests before broad validation.
- [Large generated diff hides behavior changes] → migrate status components in
  small groups and review generated API/call-site changes per group.

## Migration Plan

1. After the companion change is evaluated, inventory each candidate inline
   response against the matching component.
2. Replace only complete matches in small status-code groups and regenerate.
3. Adapt only internal response mapping required by compilation.
4. Run focused and full validation; rollback by restoring inline responses and
   regenerating if behavior differs.
