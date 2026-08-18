## Why

The Zotero OpenAPI input defines reusable standard HTTP error responses but
continues to repeat equivalent inline response objects across many operations.
The repetition obscures the shared API contract and makes future response
updates error-prone.

## What Changes

- Evaluate and, if approved after the schema-type change, replace semantically
  identical inline standard error responses with existing reusable response
  components.
- Preserve endpoint-specific response headers, bodies, and descriptions when
  they differ from the standard component.
- Confirm the resulting Progenitor client preserves current response handling
  and error mapping behavior.

## Capabilities

### New Capabilities
- `zotero-standard-response-contract`: Reusable standard HTTP response
  definitions in the Zotero OpenAPI input.

### Modified Capabilities
- `zotero-module-boundary`: Internal Zotero error mapping remains insulated from
  generated response-shape changes.

## Impact

- Affected input: `openapi/zotero-web-api.json` response declarations.
- Affected implementation: generated client and internal Zotero error mapping
  only if regeneration changes response types.
- This is intentionally deferred until the canonical shared-schema change has
  been evaluated and accepted.
