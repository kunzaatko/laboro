## 1. Characterize the response contracts

- [x] 1.1 After `deduplicate-zotero-generated-schema-types` is evaluated,
  inventory inline standard error responses against `components.responses` and
  group only complete contract matches by status component.

  **Prerequisite satisfied:** the companion `deduplicate-zotero-generated-schema-types`
  change is complete (9/9).

  **Inventory of complete contract matches** (identical status + description +
  headers + content, no endpoint-specific metadata):

  | Component | Status | Inline occurrences replaced |
  |---|---|---|
  | `Forbidden` | 403 | 49 |
  | `BadRequest` | 400 | 36 |
  | `NotFound` | 404 | 30 |
  | `NotModified` | 304 | 29 |
  | `Conflict` | 409 | 16 |
  | `PreconditionFailed` | 412 | 15 |
  | `PreconditionRequired` | 428 | 9 |
  | `PayloadTooLarge` | 413 | 4 |
  | `TooManyRequests` | 429 | 4 |

  **Total: 192 inline responses replaced with `#/components/responses/<name>` refs.**
  All standard components are status-only (description, no headers/content), so
  a complete match requires the inline response to be status-only with the same
  description. `InternalServerError` (500) and `ServiceUnavailable` (503) have
  no inline occurrences and were left untouched.
- [x] 1.2 Identify and document all inline responses that must remain distinct
  because they have endpoint-specific content, headers, descriptions, or retry
  semantics.

  **15 inline responses must remain distinct** (verified `remaining inline
  complete matches = 0` after replacement):

  - **13 × `204 Success (no content)`** carrying a `Last-Modified-Version`
    header (DELETE/PUT/PATCH on collections, items, searches, tags, and the
    file endpoints). The bare `NoContent` component has no headers, so these
    cannot reference it without losing the version header the write path relies
    on.
  - **1 × `204 Key deleted.`** (DELETE `/keys/{key}`) — description differs from
    the `NoContent` component's `Success (no content).`.
  - **1 × `200 Full Zotero schema document.`** (GET `/schema`) — success
    response with JSON content; not a standard error component.
  - **1 × `200 Binary file content as a stream.`** (GET
    `/{libraryType}/{libraryId}/items/{itemKey}/file`) — content + headers;
    success response, not a standard error component.

## 2. Reuse approved response components

- [ ] 2.1 Replace complete matches for one small status-code group at a time and
  regenerate the Progenitor client.
- [ ] 2.2 Adapt generated-client response/error handling only inside the Zotero
  module as compilation requires.

## 3. Verify

- [ ] 3.1 Add focused tests for representative standard error mapping and for
  retained endpoint-specific response behavior.
- [ ] 3.2 Run `just format`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`.
