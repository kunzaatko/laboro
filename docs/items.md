---
icon: lucide/file-plus
---

# Adding and enriching items

Laboro looks up DOIs, ISBNs, PMIDs and arXiv IDs with Zotero's own translators,
the same ones behind Zotero's "Add Item by Identifier". It can add the papers to
your library, fill the empty fields of items you already have, and attach an
open-access PDF. Both operations preview by default: nothing is written or
downloaded until you ask for it.

| | CLI | MCP tool |
|---|---|---|
| Look up, and add what the library lacks | `laboro item add IDENTIFIER... [--apply]` | `zotero_lookup_identifier` (`add: true` writes) |
| Fill empty fields of library items | `laboro item enrich [IDENTIFIER...] [--item KEY...] [--collection NAME_OR_KEY...] [--all] [--apply]` | `zotero_enrich_items` (`apply: true` writes) |
| List item metadata (read-only) | `laboro item list [--item KEY...] [--collection NAME_OR_KEY...] [--all] [--json]` | – |

## Listing items

`item list` prints the selected top-level items, all of them without selectors:
one tab-separated line per item with key, item type, year and title, or with
`--json` a JSON array of each item's full Zotero `data` (every field under
Zotero's own names, `key`, `version`, `creators`, `tags`, `collections` and
`DOI` included). It only reads.

```bash
laboro item list --collection Thesis
# ABCD1234	journalArticle	2023	Structured illumination microscopy …

# Items of a collection without a DOI:
laboro item list --collection Thesis --json | jq -r '.[] | select((.DOI // "") == "") | .key'

# Enrich the journal articles that have no abstract:
laboro item enrich --item $(laboro item list --json \
  | jq -r '.[] | select(.itemType == "journalArticle" and (.abstractNote // "") == "") | .key')

# Index the papers tagged "to-read":
laboro index sync --item $(laboro item list --json | jq -r '.[] | select(any((.tags // [])[]; .tag == "to-read")) | .key')
```

The `collections` of a listed item are collection keys, which `--collection`
accepts as well as names.

## The translation server

The translators run in the [Zotero translation server](https://github.com/zotero/translation-server),
a separate HTTP service that Laboro only calls. `just services-up` runs the
pinned image in the services pod on `127.0.0.1:1969` (see
[Getting started](getting-started.md#with-the-services-pod)); without the
repository:

```bash
podman run -d --name translation-server -p 127.0.0.1:1969:1969 \
  docker.io/zotero/translation-server:2.0.6
```

`[translator]` in the configuration sets its URL, the per-lookup timeout and how
many lookups run at once (default 2, because the server queries rate-limited
public APIs).

## Identifiers

| Kind | Accepted forms |
|---|---|
| DOI | `10.2307/4486062`, `doi:10.2307/4486062`, `https://doi.org/10.2307/4486062` |
| ISBN | ISBN-10 or ISBN-13, with or without hyphens or an `ISBN` prefix; the checksum must hold |
| PMID | `PMID: 30044970`, or 1–8 bare digits |
| arXiv | `1706.03762`, `arXiv:1706.03762v5`, `hep-th/9901001`, `https://arxiv.org/abs/1706.03762` |

Anything else is reported as `invalid` without a request. The same work given
twice (a DOI and its URL, an ISBN-10 and its ISBN-13) is looked up once.

## Adding

```bash
laboro item add 10.2307/4486062 arXiv:1706.03762
```

```text
+ found doi:10.2307/4486062 "Can History Be Open Source? Wikipedia and the Future of the Past" (journalArticle)
  pdf none_found: no open-access PDF is known
+ found arxiv:1706.03762 "Attention Is All You Need" (preprint)
  pdf would_attach submitted https://arxiv.org/pdf/1706.03762
item add: found=2 total=2 pdf: none_found=1 would_attach=1 (preview: nothing written; --apply creates the found items and attaches their PDFs)
```

Before creating anything, Laboro searches the library for an item with the same
DOI, ISBN, arXiv ID or PMID (in its fields, its `extra` lines or its URL). Such
an identifier is a `duplicate` and is not created unless you pass
`--allow-duplicate`. `--apply` creates the rest, in batches of 50, optionally
into collections (`--collection KEY`) and with tags (`--tag`).

| Status | Means |
|---|---|
| `found` | translated and not in the library; `--apply` creates it |
| `added` | created; the line shows the new key |
| `duplicate` | the library already has it; the line shows the existing key |
| `not_found` | the translation server found no metadata |
| `invalid` | not a recognised identifier; nothing was sent |
| `failed` | the lookup, the duplicate check or the write failed |

Child notes the server returns (such as an arXiv comment) are shown but never
created.

## Enriching

```bash
laboro item enrich --collection Thesis          # preview
laboro item enrich --collection Thesis --apply  # write
```

`item enrich` takes identifiers (it enriches the library items that carry them)
or the selectors `--item`, `--collection` and `--all`, like `index sync`; the
first two take several values each (identifiers go before `--item` or after
`--`).
Collections and `--all` take regular top-level items; attachments and notes are
never enriched. Each item is looked up by its first identifier: `DOI`, an
`extra` line `DOI: …`, `ISBN`, its arXiv ID, an `extra` line `PMID: …`, or a
doi.org URL.

The merge only fills what is empty:

- a field is filled when the item's type has it, the item's value is empty and
  the translation's is not; the item type never changes;
- `extra`, tags, notes, collections, relations, `accessDate` and
  `libraryCatalog` are never written, and creators only when the item has none;
- a non-empty value that differs from the translation is a **conflict**: it is
  listed and kept. Values that differ only in case or whitespace (and ISBNs in
  their hyphens and order) are equal.

```text
+ would_fill ABCD2345 "Can History Be Open Source?" doi:10.2307/4486062 fill=pages,volume
  pdf none_found: no open-access PDF is known
  conflict date: keeps "2006", translation has "2006-06-01"
```

| Status | Means |
|---|---|
| `would_fill` | empty fields would be filled; `--apply` writes them |
| `filled` | written, conditional on the item's version |
| `unchanged` | nothing to fill (there may still be conflicts) |
| `skipped` | no identifier, not a regular item, or no metadata found |
| `not_in_library` | no item carries the identifier; use `item add` |
| `conflict` | the item changed since it was read; nothing was written, run again |
| `failed` | reading, translating or writing failed |

When an identifier translates to another item type (an arXiv preprint for a
journal article, say), the item keeps its type, only its own fields are filled,
and a warning names the rest. A preprint's DataCite DOI and date can then fill
an empty `DOI` or `date` of the article; check the preview.

## PDFs

When `item add --apply` creates an item, and when `item enrich --apply` writes
for an item without a PDF attachment, Laboro attaches an open-access PDF if one
is known:

- for a DOI, it asks Zotero's open-access resolver (`services.zotero.org`, what
  Zotero's "Find Available PDF" uses);
- for an arXiv ID, the PDF on arxiv.org;
- the published version comes first, then the accepted manuscript, then the
  submitted preprint; each candidate is downloaded until one is really a PDF
  (publisher pages that answer with a bot check are skipped), up to 200 MB.

The PDF becomes a stored child attachment named after its version
("Published Version", "Accepted Version", "Submitted Version"), as Zotero
desktop names them. A preview only names the PDF (`would_attach`); `present`
means the item has one already. A PDF that cannot be attached never undoes or
fails the item's own write. Through the web API the file counts against your
zotero.org storage quota; a full quota is reported as `failed`.

## Where the writes go

With Zotero 10 or later running, the writes go to its local API, so they appear
at once and do not touch the zotero.org rate limits. The first write asks for
permission: Zotero shows a dialog naming Laboro.

- **Always Allow** stores a key for this Zotero installation (in
  `zotero-local-keys.json` in the [cache directory](configuration.md#the-cache-directory),
  readable only by you; it is never printed or logged).
- **Allow** permits this one operation.
- **Deny** ends the operation with an error; nothing is written, not through the
  web API either.

The MCP tool call, or the CLI command, waits while the dialog is open (up to five
minutes). When Zotero is not running, or is older than version 10, the writes go
to the web API instead, which needs a write-enabled API key and your numeric
library ID (see [MCP clients](mcp-clients.md#write-tools)); the result then says
why. One operation never switches between the two.

The other write tools (`zotero_write_items` and the rest) keep writing through
the web API.

## Caching

Answers of the translation server and of the open-access resolver are cached in
`translator/` in the [cache directory](configuration.md#the-cache-directory), so
a preview followed by `--apply` looks each identifier up once. An answer is
dropped once a write has used it, and expires after 7 days otherwise (a
`not_found` answer after one hour, because public sources sometimes fail
briefly); a failed or conflicting write keeps it for the retry. The plan itself is never cached:
duplicates and fills are worked out again against the library on every run.
`--refresh` (MCP: `refresh: true`) asks again and overwrites the cached answers;
use it when a lookup said `not_found` because a public source was briefly
unavailable and you don't want to wait for the hour to pass.

## Privacy

Identifiers, and nothing else from your library, leave your machine:

- every identifier goes to the translation server, which asks public sources
  (Crossref, DataCite, the Library of Congress and other ISBN catalogues,
  PubMed, arXiv);
- DOIs go to Zotero's open-access resolver at `services.zotero.org`, and PDFs
  are downloaded from the hosts it names or from arxiv.org.

`item enrich --all` sends the identifiers of every selected item.
