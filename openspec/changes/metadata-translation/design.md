## Context

The Zotero translation server (`zotero/translation-server`, Docker Hub `2.0.6`, 2025-01-21) bundles Zotero's translators behind `POST /search` (identifier → items), `POST /web` (URL → items or a 300 multiple-choice list), `/import` and `/export`. Probed on 2026-12-17 with public identifiers:

- a DOI returned a `journalArticle` (one returned a `conferencePaper`) with `libraryCatalog: "DOI.org (Crossref)"` and an `accessDate`;
- an ISBN returned a `book` from the Library of Congress with subject headings as automatic tags (`type: 1`) and both ISBNs in one field (`"9780262033848 9780262533058"`);
- an arXiv ID returned a `preprint` (date of the latest version, DataCite DOI `10.48550/arXiv.…`, `extra: "arXiv:… [cs.CL]"`) plus a child `note` item (the arXiv comment);
- a PMID returned a `journalArticle` with MeSH tags;
- a `https://doi.org/…` URL worked as an identifier;
- two identifiers in one request returned only the first one's item;
- an unknown DOI or unrecognised text answered `501` ("No items returned from any translator", "No identifiers found").

Items come with `key` and `version` fields of the server's own making.

## Goals / Non-Goals

**Goals:** look up an identifier and see its metadata; add it to the library on request without creating duplicates; fill empty fields of existing items from their identifier; preview before writing; the same behaviour from MCP and CLI.

**Non-Goals (v1):** fetching PDFs ("Find Available PDF"); translating arbitrary web pages (`/web` and its multiple-choice flow); finding identifiers from titles; changing an item's type; merging tags or creating child notes during enrichment; resolving an arXiv preprint to its published version; retraction checks.

## Decisions

### D1. The translation server is an external service

Like MinerU, Laboro never starts it: `just services-up` runs `docker.io/zotero/translation-server` pinned by version and digest in the `laboro` pod for every tier (including `none`), on port 1969; `services-ready` waits for it. Configuration: `[translator] base_url` (default `http://127.0.0.1:1969`), `timeout_secs` (default 60), `concurrency` (default 2, range 1–64; lookups in flight, because the server queries rate-limited public APIs). The image bundles translators as of its build date; a newer image or a source build is a pin change.

### D2. Identifiers are recognised and normalised locally

Accepted forms: DOI (`10.…`, `doi:` prefix, `https://doi.org/…` and `dx.doi.org` URLs); ISBN-10/13 (hyphens and spaces allowed, checksum verified); PMID (`PMID:` prefix, or a bare string of 1–8 digits); arXiv (new `2101.01234v2` and old `hep-th/9901001` styles, `arXiv:` prefix, `arxiv.org/abs|pdf` URLs). A 10- or 13-digit string is an ISBN only if its checksum holds. Each identifier is sent alone, normalised (DOI lower-cased, ISBN digits only, arXiv without version suffix unless given), because the server answers only the first identifier of a request. Unrecognised input is rejected without a request.

### D3. Translated items become library item data

The server's `key` and `version` are dropped. Fields are kept only if the Zotero schema (the checked-in item-type schema) lists them for the item type; dropped fields are reported as warnings. Creators and tags keep their form (`type: 1` automatic tags). Child `note` items are returned in the lookup result but not created. `accessDate` and `libraryCatalog` are kept when adding, as Zotero desktop does.

### D4. Adding checks for duplicates

Before creating, the library is searched for an item with the same identifier: DOI in `DOI` or an `extra` line `DOI: …`; ISBN in `ISBN` (any of its values, compared as digits); arXiv ID in `archiveID`, `extra` (`arXiv:`) or an arxiv.org `url`; PMID in `extra` (`PMID:`). A match returns the existing key with status `duplicate` and creates nothing unless `allow_duplicate` is set. Identifiers repeated in one request are looked up once. Creation uses the web API in batches of at most 50, with optional `collections` (keys) and `tags` applied to every created item.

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

Per identifier or item: `status` (`found`, `added`, `duplicate`, `not_found`, `invalid`, `failed` for lookups; `filled`, `would_fill`, `unchanged`, `skipped`, `not_in_library`, `conflict`, `failed` for enrichment), the item key, the translated item (lookup) or the `filled` fields and `conflicts` (enrichment), warnings, and the new item version after a write. Batch outcomes follow the write tools' envelope (`summary`, `context`, `results`, `warnings`, `partial_failures`). The CLI prints one line per item and a summary; `--json` prints the structured result.

### D9. Tests

Identifier parsing, conversion and merge are pure functions with unit tests. The translator client is tested with httpmock and recorded responses of public identifiers. A live translator test runs only when `TRANSLATOR_URL` is set. Creating and patching are covered by the existing write path; one write-integration test (gate profile only) adds an item by identifier to the test library, enriches a thinned copy and trashes both.
