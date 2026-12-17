## Why

Adding a paper to Zotero by identifier, and repairing items with thin metadata, are routine research chores that a model should be able to do for you. Zotero desktop does both with its translators ("Add Item by Identifier"), but neither the local API nor the web API exposes them. The Zotero translation server runs the same translators as a small HTTP service: given a DOI, ISBN, PMID or arXiv ID it returns the item in Zotero API JSON.

## What Changes

- **Translator service.** The Zotero translation server (`zotero/translation-server`, pinned) joins Qdrant and MinerU in the services pod. Laboro is only its HTTP client, configured by a new `[translator]` namespace (`base_url`, `timeout_seconds`, `concurrency`). Its answers are cached for a week until a write uses them, so a preview followed by the write asks once.
- **Look up and add by identifier.** New MCP tool `zotero_lookup_identifier`: identifiers in, translated metadata out. With `add: true` the items are created in the library (optionally in collections and with tags), each with an open-access PDF when one is known, unless the library already holds an item with the same identifier. CLI: `laboro item add <IDENTIFIER>...`, preview by default, `--apply` writes.
- **Open-access PDFs.** PDFs come from Zotero's open-access resolver (`services.zotero.org`, as Zotero's "Find Available PDF") for DOIs and from arXiv, best version first; previews only name them.
- **Local writes.** The two operations write through Zotero 10's local API when it is available (asking the user once in Zotero for a key), else through the web API; a denial is an error. The core write tools stay on the web API (the follow-up change `local-first-writes` moves them).
- **Enrich existing items.** New MCP tool `zotero_enrich_items`: for library items (by key, or found by an identifier), look up their identifier and fill the fields that are empty, keeping the item's type and existing values; differing values are reported as conflicts, not overwritten. Items without a PDF get an open-access one. Preview by default; `apply: true` writes with optimistic concurrency. CLI: `laboro item enrich` with `--item`, `--collection`, `--all` or identifiers, `--apply` writes.

## Capabilities

### New Capabilities
- `zotero-metadata-translation`: identifier recognition, translator lookups, adding with duplicate detection, the enrichment merge, the MCP tools and CLI commands.

### Modified Capabilities
- `semantic-index-configuration`: the `[translator]` namespace.
- `zotero-write-tools`: the write surface gains the two translation tools, which write local-first.
- `zotero-library-driver`: write selection stays remote-only except for the translation operations' local write path; the local authorisation endpoint joins the OpenAPI input.
- `zotero-module-boundary`: the write capability allows that local write path.

## Impact

- New modules: `src/zotero/translation` (identifier parsing, merge, conversion; synchronous) and a translator HTTP client; MCP tool handlers and a CLI `item` command group as thin adapters.
- `justfile`: the translator container in `services-up` for every tier, a readiness check in `services-ready`.
- Docs site: a page on adding and enriching items; the configuration sample gains `[translator]`.
- Privacy: identifiers are sent to the translation server, which queries public sources (Crossref, DataCite, the Library of Congress and other ISBN catalogues, PubMed, arXiv); DOIs go to Zotero's open-access resolver and PDFs are downloaded from the hosts it names. Local API keys are stored in a private file under the cache directory.
- OpenAPI: item data schemas keep every field (a fix for the core write tools too), the local authorisation endpoint is added.
