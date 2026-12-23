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
| Fill empty fields of library items | `laboro item enrich [IDENTIFIER...] [--item KEY_OR_TITLE...] [--collection NAME_OR_KEY...] [--all] [--apply [--interactive]]` | `zotero_enrich_items` (`apply: true` writes) |
| List item metadata (read-only) | `laboro item list [--item KEY_OR_TITLE...] [--collection NAME_OR_KEY...] [--all] [--json]` | – |

## Listing items

![laboro item list, then its JSON through jq into item enrich](assets/demo/list.gif){ .demo loading=lazy }

`item list` prints the selected top-level items, all of them without selectors.
It only reads. On a terminal it prints aligned columns under bold headers: the
key (dimmed), the citation key, the item type, the year and the title
(italic), cut with `…` to fit the terminal's width. When the terminal is too
narrow, the citation key column goes first, then the item type.

```text
Key       Citation key       Type            Year  Title
ABCD1234  heintzmann2023sim  journalArticle  2023  Structured illumination microscopy with…
EFGH5678                     book            1993  Principles of optics
```

Piped to another program, it prints one tab-separated line per item with key,
item type, year, citation key and the whole title, without styles. With
`--json` it prints a JSON array of each item's full Zotero `data` (every field
under Zotero's own names, `key`, `version`, `creators`, `tags`, `collections`,
`citationKey` and `DOI` included).

```bash
laboro item list --collection Thesis | cat
# ABCD1234	journalArticle	2023	heintzmann2023sim	Structured illumination microscopy …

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

### Citation keys

`--item` accepts citation keys, here and in every command that has it (see
[selectors](indexing.md#selectors)): `laboro index sync --item heintzmann2023sim`.
Laboro reads Zotero's `citationKey` field, which Better BibTeX fills (or you
set by hand); keys kept only in the Extra field are not read. A value that is
not an item key is searched with Zotero's quick search and matched exactly,
case included, against the citation keys of top-level items; when no item has
it, it is taken as an exact title. A citation key that several items share
fails the command, naming the items.

## The translation server

The translators run in the [Zotero translation server](https://github.com/zotero/translation-server),
a separate HTTP service that Laboro only calls. `just services-up` runs the
pinned image in the services pod on `127.0.0.1:1969` (see
[Getting started](getting-started.md#start-qdrant-and-mineru)); without the
repository:

```bash
podman run -d --name translation-server -p 127.0.0.1:1969:1969 \
  docker.io/zotero/translation-server:2.0.6
```

`[translator]` in the configuration sets its URL, the per-lookup timeout and how
many lookups run at once (default 2, because the server queries rate-limited
public APIs).

### Progress

In a terminal, `item add` and `item enrich` show what they do on stderr (never
with `--json`, and never on stdout, which keeps the report). A spinner names
the step: reading the schema and the selected items, checking the library,
looking for PDFs, writing. While identifiers are looked up, one row counts the
lookups done with the elapsed time and the time left, and a line per
identifier in flight shows its clock:

```text
 lookup [========>               ]        4/11 identifiers  5.4s elapsed, ≈ 9.4s left
⠋   2.1s  doi:10.1038/s41592-018-0239-0
⠋   0.8s  arxiv:2003.08934
```

The time left is the mean time of a lookup measured so far, times the lookups
left, divided by `[translator].concurrency`; until a first lookup is back, the
bar is a moving wave. A finished lookup's line shows ✓ (✗ when it failed or
found nothing), fades and leaves the list.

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

![laboro item add previewing a new paper and a duplicate](assets/demo/add.gif){ .demo loading=lazy }

```bash
laboro item add 10.2307/4486062 arXiv:1706.03762
```

```text
+ found doi:10.2307/4486062 "Can History Be Open Source? Wikipedia and the Future of the Past" (journalArticle)
  = pdf none_found: no open-access PDF is known
+ found arxiv:1706.03762 "Attention Is All You Need" (preprint)
  + pdf would_attach submitted https://arxiv.org/pdf/1706.03762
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
+ would_fill ABCD2345 "Can History Be Open Source?" doi:10.2307/4486062
  + pages: "117-146"
  + volume: "93"
  ~ date: keeps "2006", translation has "2006-06-01"
  = pdf none_found: no open-access PDF is known
```

Rows start with a symbol, as in a diff and the [index plans](indexing.md#dry-runs):
`+` a field to fill or a PDF to attach (green on a terminal), `~` a kept
conflict (yellow), `=` nothing changes (dim), `!` a failure (red). On a
terminal, long titles and values are shortened to fit; piped output keeps them
whole and drops the colours. Warnings follow as `warning: …` rows, and the
summary line keeps its `key=value` counts.

| Status | Means |
|---|---|
| `would_fill` | empty fields would be filled; `--apply` writes them |
| `filled` | written, conditional on the item's version |
| `unchanged` | nothing to fill (there may still be conflicts) |
| `skipped` | no identifier, not a regular item, or no metadata found |
| `not_in_library` | no item carries the identifier; use `item add` |
| `conflict` | the item changed since it was read; nothing was written, run again |
| `failed` | reading, translating or writing failed |
| `declined` | skipped in an [interactive review](#reviewing-each-item) |

When an identifier translates to another item type (an arXiv preprint for a
journal article, say), the item keeps its type, only its own fields are filled,
and a warning names the rest. A field of the other type fills the item's field
that Zotero maps to the same base field, as Zotero does when you change an item's
type: a conference paper's `proceedingsTitle` fills a journal article's
`publicationTitle`. A preprint's DataCite DOI and date can then fill
an empty `DOI` or `date` of the article; check the preview.

### Reviewing each item

```bash
laboro item enrich --collection Thesis --apply --interactive
```

`--interactive` (`-i`) shows each item with changes and asks before writing it:

```text
+2 applied  ~1 partial  -1 declined  8 left
ABCD2345 "Can History Be Open Source?" doi:10.2307/4486062
  + pages: 117-146
  ~ date: 2006 → 2006-06-01
  + pdf: published https://example.org/paper.pdf
apply? [y,n,e,a,q,?]
```

`y` applies it, `n` skips it, `e` chooses its fields, `a` applies it and all
remaining items, `q` stops (the rest are skipped) and `?` lists the keys. Each
accepted item is written before the next one is shown; skipped items are
`declined`. The first line counts the items applied, partly applied (some
changes left out with `e`) and declined so far, and those left.

`e` opens a checkbox list: fills and the PDF are checked, conflicts are not.
Checking a conflict overwrites the item's value, which nothing else does.
`j`/`k` or the arrows move, `g`/`G` go to the first or last line, space
toggles, `a` toggles all, Enter writes the checked lines, Esc or `q` returns.

`--interactive` needs `--apply` and a terminal, and does not combine with
`--json`.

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

These writes follow the rule of every Laboro write: the local API of a running
Zotero 10 first, the web API otherwise; see
[Where writes go](mcp-clients.md#where-writes-go). The result says which API
wrote (`source`), and why the web API did when a local Zotero runs but cannot
write. A PDF upload goes to the same API as its item. `--write-backend local|web`
on `item add` and `item enrich` fixes the API for one command.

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
