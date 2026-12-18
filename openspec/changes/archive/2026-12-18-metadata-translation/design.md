## Context

The Zotero translation server (`zotero/translation-server`, Docker Hub `2.0.6`, 2025-01-21) bundles Zotero's translators behind `POST /search` (identifier → items), `POST /web` (URL → items or a 300 multiple-choice list), `/import` and `/export`. Probed on 2026-12-17 with public identifiers:

- a DOI returned a `journalArticle` (one returned a `conferencePaper`) with `libraryCatalog: "DOI.org (Crossref)"` and an `accessDate`;
- an ISBN returned a `book` from the Library of Congress with subject headings as automatic tags (`type: 1`) and both ISBNs in one field (`"9780262033848 9780262533058"`);
- an arXiv ID returned a `preprint` (date of the latest version, DataCite DOI `10.48550/arXiv.…`, `extra: "arXiv:… [cs.CL]"`) plus a child `note` item (the arXiv comment);
- a PMID returned a `journalArticle` with MeSH tags;
- a `https://doi.org/…` URL worked as an identifier;
- two identifiers in one request returned only the first one's item;
- an unknown DOI or unrecognised text answered `501` ("No items returned from any translator", "No identifiers found").

Items come with `key` and `version` fields of the server's own making. The server never returns attachments (`/search` and `/web` gave empty `attachments` for arXiv, IEEE and PLOS items).

Zotero's open-access resolver (what Zotero desktop's "Find Available PDF" asks), `POST https://services.zotero.org/oa/search` with `{"doi": …}`, answers an array of `{url?, pageURL, version}` with `version` one of `publishedVersion`, `acceptedVersion`, `submittedVersion`; only entries with `url` point at a PDF. Probed: `10.1371/journal.pone.0000308` → a PMC PDF; `10.1016/j.celrep.2018.06.105` → a cell.com PDF and a bioRxiv PDF; `10.1109/CVPR.2016.90` → `[]`. Publisher URLs often answer with an HTML bot challenge instead of the PDF.

Zotero 10 (verified on 10.0.10) has a write-capable local API (`chrome/content/zotero/xpcom/server/server_localAPI.js`): writes need a local key in `Zotero-API-Key` and the server's ID in `Zotero-Server-ID` (missing: 428, another server's: 412); keys come from `POST /api/local/authorize`, which blocks on a dialog (Allow: single-use key; Always Allow: persistent; Deny: 403 `{"denied": true}`); file uploads use the web API's authorize → upload → register flow with the upload URL on the local server; local versions are unrelated to web versions.

## Goals / Non-Goals

**Goals:** look up an identifier and see its metadata; add it to the library on request without creating duplicates; fill empty fields of existing items from their identifier; preview before writing; the same behaviour from MCP and CLI.

**Non-Goals (v1):** PDFs from sources other than the open-access resolver and arXiv (proxies, publisher logins, Unpaywall keys); translating arbitrary web pages (`/web` and its multiple-choice flow); finding identifiers from titles; changing an item's type; merging tags or creating child notes during enrichment; resolving an arXiv preprint to its published version; retraction checks; changing where the core write tools (`zotero_write_items` and the others) write, which the follow-up change `local-first-writes` does for every write tool (D12).

## Decisions

### D1. The translation server is an external service

Like MinerU, Laboro never starts it: `just services-up` runs `docker.io/zotero/translation-server` pinned by version and digest in the `laboro` pod for every tier (including `none`), on port 1969; `services-ready` waits for it. Configuration: `[translator] base_url` (default `http://127.0.0.1:1969`), `timeout_seconds` (default 60; named like `[mineru]` and `[enrichment]` `timeout_seconds`, not `timeout_secs` as first proposed), `concurrency` (default 2, range 1–64; lookups in flight, because the server queries rate-limited public APIs). The prebuilt image (2.0.6) is linux/arm64 only and bundles translators from January 2025, while upstream's source is maintained (server commit `dc641b4e`, 2026-12-07; translators pinned at 2026-11-24). `just translator-image [translators]` therefore builds the pinned `TRANSLATION_SERVER_REF` from source (`deploy/translator/Containerfile`: Node 24, the submodule commits the server pins, an optional `zotero/translators` ref such as `master`), for the host's architecture; unlike upstream's image it fetches nothing at start-up. `TRANSLATOR_FROM=source` (or `LABORO_TRANSLATOR_FROM`) makes `services-up` run it, building it when missing; the default stays the prebuilt image.

### D2. Identifiers are recognised and normalised locally

Accepted forms: DOI (`10.…`, `doi:` prefix, `https://doi.org/…` and `dx.doi.org` URLs); ISBN-10/13 (hyphens and spaces allowed, checksum verified); PMID (`PMID:` prefix, or a bare string of 1–8 digits); arXiv (new `2101.01234v2` and old `hep-th/9901001` styles, `arXiv:` prefix, `arxiv.org/abs|pdf` URLs). A 10- or 13-digit string is an ISBN only if its checksum holds. Each identifier is sent alone, normalised (DOI lower-cased, ISBN digits only, arXiv without version suffix unless given), because the server answers only the first identifier of a request. Unrecognised input is rejected without a request.

### D3. Translated items become library item data

The server's `key` and `version` are dropped. Fields are kept only if the Zotero schema lists them for the item type (the schema is read at run time through the driver, local API first, web API as fallback, rather than from a checked-in copy, so it matches the running Zotero); dropped fields are reported as warnings. Creators and tags keep their form (`type: 1` automatic tags). Child `note` items are returned in the lookup result but not created. `accessDate` and `libraryCatalog` are kept when adding, as Zotero desktop does.

### D4. Adding checks for duplicates

Before creating, the library is searched for an item with the same identifier: DOI in `DOI` or an `extra` line `DOI: …`; ISBN in `ISBN` (any of its values, compared as digits); arXiv ID in `archiveID`, `extra` (`arXiv:`) or an arxiv.org `url`; PMID in `extra` (`PMID:`). A match returns the existing key with status `duplicate` and creates nothing unless `allow_duplicate` is set. Identifiers repeated in one request are looked up once. Creation goes to the write backend of D12 in batches of at most 50, with optional `collections` (keys) and `tags` applied to every created item.

The search reads few items instead of the whole library: one quick search per identifier of the work (the requested one and those of the translation) with `qmode=everything` and `itemType=-attachment` (which matches identifier fields and `extra`; `titleCreatorYear` does not), and one `titleCreatorYear` search for the translated title, at most 50 candidates each; the candidates are then compared under the rules above.

### D5. Enrichment finds an identifier for each item

For a library item, the first present identifier is used: `DOI` field, `extra` `DOI:` line, `ISBN` field (first valid value), `archiveID` / `extra` `arXiv:` / arxiv.org `url`, `extra` `PMID:`, a doi.org `url`. Items without one are skipped (`no identifier`). Attachments and notes are never enriched; a selection by collection or `--all` takes regular top-level items. An identifier given instead of an item key selects the library item that matches it under D4; no match is `not in library` (use `item add`). A caller may pair a key with an explicit identifier to override the derived one.

### D6. The merge fills empty fields and reports conflicts

- A field is filled when the item's type has it, the item's value is empty and the translated value is not. The item's type never changes.
- Never written: `itemType`, `key`, `version`, `dateAdded`, `dateModified`, `accessDate`, `libraryCatalog`, `extra`, tags, notes, relations, collections.
- A non-empty item value that differs from the translated one is a conflict `{field, current, translated}` and is left alone. Values that differ only in case, whitespace or (for ISBN) hyphens and ordering are equal.
- Creators are filled only when the item has none; otherwise a differing creator list is one `creators` conflict.
- The patch carries the item's version as `If-Unmodified-Since-Version`; a `412` is reported as a conflict to retry, never forced.

### D7. Preview by default

MCP: `zotero_lookup_identifier` writes only with `add: true`; `zotero_enrich_items` only with `apply: true`. CLI: `laboro item add` and `laboro item enrich` print the plan and write only with `--apply`. The preview and the write report the same per-item result.

### D8. Results

Per identifier or item: `status` (`found`, `added`, `duplicate`, `not_found`, `invalid`, `failed` for lookups; `filled`, `would_fill`, `unchanged`, `skipped`, `not_in_library`, `conflict`, `failed` for enrichment), the item key, the translated item (lookup) or the `filled` fields and `conflicts` (enrichment), warnings, the new item version after a write, and `pdf` (D11). Field conflicts do not change the status (an item with fills and conflicts is `would_fill`/`filled`); `conflict` is reserved for the 412 of a write. An unrecognised identifier given to enrichment is `skipped`. One MCP call takes at most 100 identifiers or items, so a call stays within a tool timeout. Batch outcomes follow the write tools' envelope (`summary`, `context`, `results`, `warnings`, `partial_failures`). The CLI prints one line per item and a summary; `--json` prints the structured result.

### D9. Tests

Identifier parsing, conversion and merge are pure functions with unit tests. The translator client is tested with httpmock and recorded responses of public identifiers. A live translator test runs only when `TRANSLATOR_URL` is set. Creating and patching are covered by the existing write path; one write-integration test (gate profile only) adds an item by identifier to the test library, enriches a thinned copy and trashes both.

### D10. Translator answers are cached until a write uses them

A preview followed by the write would otherwise ask the translation server (and the public sources behind it) twice. Every `/search` answer, including a 501 not-found, is stored under `<cache_dir>/translator/` in a file named by the SHA-256 of the normalised identifier (`kind:value`), with the answer, the fetch time and the server URL; open-access resolver answers (D11) are stored the same way under `oa:doi:<doi>`. Lookups read the cache first. The cache holds translations, not plans: duplicate checks and merges are recomputed against the library on every run, so a stale plan is never written. An entry is removed after the write that used it succeeds (`added`, `filled`, `attached`) and kept when the write fails or conflicts, so the retry needs no request, and when nothing is written (`duplicate`, `unchanged`, `skipped`). Unused entries expire after 7 days (`TRANSLATION_CACHE_TTL`, checked on read); not-found answers after one hour (`NOT_FOUND_TTL`), because public sources give them transiently (a PLOS DOI answered 501 once and 200 on retry) and a week-long negative entry would hide the item. `--refresh` / `refresh: true` bypass and overwrite the entries. Writes are atomic (temporary file and rename, the helper shared with the MinerU and enrichment caches) and a partial or foreign file reads as a miss, because the MCP server takes no index lock. `index status` reports the cache like the other caches.

### D11. PDFs come from the open-access resolver and arXiv

`item add` (when it writes) always also tries to attach a PDF to each created item; `item enrich` first checks whether the item has a child PDF attachment (`contentType: application/pdf`, stored or linked file) and otherwise tries to attach one. Candidates are the resolver's entries with a `url` for the work's DOI (one request, cached as in D10) and `https://arxiv.org/pdf/<id>` for an arXiv ID (submitted version), ordered published, accepted, submitted ("best available, any version"). On write each candidate is downloaded in turn until one is a PDF: the body must start with `%PDF-` (HTML challenge pages are skipped), at most 200 MB, 120-second timeout. The PDF becomes an `imported_url` child attachment with `url` set to the PDF URL, `contentType: application/pdf`, the title Zotero desktop gives ("Published Version", "Accepted Version", "Submitted Version") and a file name from the item title or the URL; the file goes through the upload flow of the backend the operation writes to. A preview resolves candidates only and downloads nothing. Each result carries `pdf: {status, version, url, key, message}` with status `present`, `would_attach`, `attached`, `none_found` or `failed`; a PDF failure never undoes or fails the item's own write, and an attachment whose upload fails is deleted again. A web upload counts against the user's zotero.org storage; a 413 is reported as `failed` with that reason.

DOIs now also go to `services.zotero.org` and the PDF hosts it names, and arXiv IDs to arxiv.org.

### D12. The translation operations write local-first

Writes of the translation operations (create items, patch items, create an attachment and upload its file) go to Zotero's local API when Zotero 10 or later runs with it, else to the web API. The backend is chosen once per operation, right before its first write, and never changes afterwards; a failed write is not retried on the other backend.

- The web API is used only when, before any write, the local API is not there (disabled, Zotero not running, or local reads disabled), does not answer, or has no write support (no `Zotero-Server-ID`, or `/api/local/authorize` answers 404/405/501). The result then carries a warning naming the reason when a local API was running.
- A denied authorisation (403) or a failed one (prompt timeout after 300 s, 429) is an error of the operation: the user said no to writes on this machine, so nothing is written through the web API either.
- Keys are requested only when a write needs one (the MCP tool call and the CLI wait for the dialog; the tool descriptions say so). Persistent keys are stored per server ID in `<cache_dir>/zotero-local-keys.json` (mode 0600) and never logged or printed; single-use keys are used for the operation and not stored. A 401 drops the stored key and asks once more.
- Versions are read from the backend that is written: an enrichment planned from web reads but written locally (or the reverse) reads each item again from the writing backend and plans its fills again.
- Every request, the authorisation included, goes through the generated SDK and the execution gateway: `POST /local/authorize` (local base URL `…/api`) is part of the OpenAPI document as a local-only operation, and the local write transport adds `Zotero-Server-ID` to every request. Only the upload of the file bytes goes to the URL the upload authorisation returns, as on the web.
- `ZoteroDriver::write_service` stays remote-only and the core write tools keep writing through the web API; the follow-up change `local-first-writes` generalises this routing, with a configuration override, to every write tool.

### D13. Tests

Unit tests with httpmock cover the resolver client and its cache, candidate ordering, PDF sniffing and file names, the key store (mode 0600), the authorisation outcomes (stored key, single-use key, 401 re-authorisation, denial is an error, 404 falls back) and, at the MCP level, a PDF attached after an HTML challenge, local writes with the key and server ID, a denial that writes nothing, and the web fallback with its warning. Recorded resolver answers for the public DOIs above are fixtures. Local writes are never run against a user's library by the test suite; a live local-write test would need an approved key and is left to the follow-up change's test profile.

## Deviations found while implementing

- **Dropped item fields.** The generated `ItemData`, `ItemPatch` and `ReadItemData` types dropped every field they did not declare (typify ignores `additionalProperties: true`), so creates and patches lost `DOI`, `date` and the other type-specific fields, for the core write tools too. The OpenAPI document now declares `additionalProperties: {}`, which typify turns into a flattened `extra` map; `ReadItemData` no longer declares the `extra` field, whose name would collide with that map. Committed separately (`fix(zotero): keep type-specific item fields`) with regression tests on `zotero_write_items` creates and patches and on typed reads.
- **Upload registration.** Zotero answers the registration of an upload with 204, which the generated operation (typed by its 200 answer; progenitor cannot generate an operation with a JSON 200 and an empty 204) reports as unexpected, so every attachment upload failed after the bytes were sent. Fixed separately (`fix(zotero): accept the 204 that registers an upload`).
- **Authorisation 403.** The OpenAPI operation declares the 403 without a body schema: the execution gateway takes operations whose error responses have no typed body. The status alone identifies a denial, because a disabled local API already fails the local read health check.
