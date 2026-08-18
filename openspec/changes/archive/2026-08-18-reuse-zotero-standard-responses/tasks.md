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

- [x] 2.1 Replace complete matches for one small status-code group at a time and
  regenerate the Progenitor client.

  Replaced all 192 complete matches with `#/components/responses/<name>` refs
  (304/400/403/404/409/412/413/428/429 groups), then regenerated via
  `cargo build --workspace`. Whole-workspace build succeeds; progenitor emits
  identical generated response/error types, so there are no call-site or
  error-map diffs to review (verified below).
- [x] 2.2 Adapt generated-client response/error handling only inside the Zotero
  module as compilation requires.

  **No adaptation required.** The standard components are status-only (no
  headers/content), and the Zotero module maps errors purely by status code
  (`map_write_error`/`map_write_progenitor_error`: 412→`WriteError::Conflict`,
  everything else→`WriteError::Api{status,message}`; read path maps via
  `ZoteroApiError::Api`). Reusing the components preserves the exact status for
  every operation, so the generated client's `Error<T>`/response types are
  unchanged and no `zotero/` edits were needed. The clean workspace compile
  confirms this.

## 3. Verify

- [x] 3.1 Add focused tests for representative standard error mapping and for
  retained endpoint-specific response behavior.

  Added 4 httpmock tests in `src/httpmock_client_tests.rs` exercising the
  newly-referenced standard components through real operations:

  - `write_patch_item_403_maps_to_api_error` — `Forbidden` (403) on write
  - `read_get_item_forbidden_maps_to_api_error` — `Forbidden` (403) on read
  - `write_delete_item_409_maps_to_api_error` — `Conflict` (409)
  - `write_delete_item_428_maps_to_api_error` — `PreconditionRequired` (428)

  These complement existing coverage of `NotFound` (404), `PreconditionFailed`
  (412), and `BadRequest` (400). Endpoint-specific response behavior (the 204
  `Success (no content)` responses carrying `Last-Modified-Version`) was already
  covered by `write_delete_item_returns_new_version` and
  `write_patch_item_returns_new_version`, which assert the retained header is
  surfaced as `new_version`. All 15 httpmock tests pass.
- [x] 3.2 Run `just format`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`.

  `cargo fmt -- --check` clean; `cargo clippy ... -D warnings --no-deps` clean;
  `cargo nextest run --workspace --locked --all-features --no-fail-fast`: **288
  passed, 11 skipped**. The 14 integration-test failures are all environmental
  and unrelated to this change: 5 read integration tests require a live local
  Zotero API on `localhost:23119` with seeded fixtures (not running here), and
  9 write integration tests hit the real web API which returned 429 rate-limit
  (recorded network status). These are the same pre-existing constraints
  documented in the companion change's task 4.2. All unit + httpmock + routing
  + service tests pass, including the 4 new component-reuse regression tests.

## Adversarial review: flexibility

An adversarial reviewer (focus B: quality/flexibility/conventions) reviewed the
change against the `zotero-standard-response-contract` spec and design
non-goals. **Verdict: PASS — no flexibility or behavior regression.** Findings:

- All 192 replacements are exact contract matches (verified mechanical diff
  against the pre-change backup); no metadata dropped.
- The 15 retained inline responses (204-with-`Last-Modified-Version`, 200
  content responses) genuinely differ from the bare components and were
  correctly left distinct.
- Error mapping stays status-based and unchanged (`WriteError::Api{status}` /
  `ZoteroApiError::Api`), so component reuse does not alter observable behavior.
- Component names match upstream conventions; a future endpoint-specific
  override remains a simple one-line inline-replacement, so sharing the
  component does not reduce flexibility.

Non-blocking nits (accepted as follow-ups, not in scope): the new tests
validate regenerated-client runtime behavior rather than the source-contract
transformation itself (the transformation is instead verified by the mechanical
192/0 check above); and 304/413/429 have no new operation-level test (429 retry
behavior is already covered by client-level `retries_get_on_408_and_429_retry_after`
and `retry_after_header_on_429_pauses_following_request`).
