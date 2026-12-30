---
icon: lucide/plug
---

# MCP clients

`laboro mcp` is an MCP server on stdio by default: the client starts it as a
subprocess and talks to it over stdin and stdout. Logs go to stderr. It reads
the same [configuration](configuration.md) as the `index` commands. It can also
run on its own and serve any number of local clients over
[HTTP](#http).

## Claude Code

```bash
claude mcp add zotero -- laboro mcp
```

With a non-default configuration, or for every project of the user:

```bash
claude mcp add --scope user zotero -- laboro --config /path/to/config.toml mcp
```

## Claude Desktop

Edit `claude_desktop_config.json` (*Settings > Developer > Edit Config*; on
macOS `~/Library/Application Support/Claude/claude_desktop_config.json`, on
Windows `%APPDATA%\Claude\claude_desktop_config.json`) and restart Claude
Desktop:

```json
{
  "mcpServers": {
    "zotero": {
      "command": "/absolute/path/to/laboro",
      "args": ["mcp"]
    }
  }
}
```

Desktop applications do not always see your shell's `PATH`, so use the
absolute path that `which laboro` prints (for example
`/opt/homebrew/bin/laboro` or `~/.cargo/bin/laboro` written out in full).

## Other clients

Any client that takes the common JSON configuration works the same way:

```json
{
  "mcpServers": {
    "zotero": {
      "command": "laboro",
      "args": ["mcp"],
      "env": {
        "ZOTERO_API_KEY": "only needed for web reads and web writes"
      }
    }
  }
}
```

- Add `"--config", "/path/to/config.toml"` before `"mcp"` in `args` for a
  non-default configuration.
- Add `"--write-backend", "web"` (or `"local"`) after `"mcp"` in `args` to fix
  where this server writes, for the whole session; see
  [Where writes go](#where-writes-go).
- Add `"--scope", "Thesis"` after `"mcp"` to limit the server to a collection;
  see [Limiting to collections](#limiting-to-collections).
- The `env` block passes environment variables, such as the API key variables
  named in the configuration or
  [`LABORO_CONFIG_DIR`](configuration.md#environment-variables) to select a
  configuration directory. Prefer your client's secret storage, if it has one,
  over writing keys into a plain file.

## HTTP

With `--transport http`, `laboro mcp` serves MCP's Streamable HTTP transport
instead: you start it once, and clients connect to its URL. Zotero is checked,
and the clients and caches are set up, once for all of them.

```bash
laboro mcp --transport http
# laboro mcp: listening on http://127.0.0.1:23120/mcp
```

It runs until Ctrl-C, which closes the open sessions. Then add it to Claude Code:

```bash
claude mcp add --transport http zotero http://127.0.0.1:23120/mcp
```

or to any client that takes the common JSON configuration:

```json
{
  "mcpServers": {
    "zotero": {
      "type": "http",
      "url": "http://127.0.0.1:23120/mcp"
    }
  }
}
```

The `[mcp]` table of the [configuration](configuration.md#the-annotated-sample)
makes HTTP the default and sets the address and path; `--transport` and `--bind`
override it for one run:

```toml
[mcp]
transport = "http"
bind = "127.0.0.1:23120"   # or "[::1]:23120"; port 0 picks a free one
path = "/mcp"
```

API keys come from the server's environment, not the client's: export the
variables named in the configuration before `laboro mcp`. `--config` and
`--write-backend` work as with stdio.

!!! warning "Local only, no authentication"
    The server listens only on loopback addresses (`127.0.0.1`, `::1`); any
    other `bind` is an error, because remote access needs authentication, which
    Laboro does not support yet. Every program running on your machine can
    still call the tools, writes included, while the server runs. Browser
    pages from other sites cannot: requests whose `Origin` is not `localhost`,
    `127.0.0.1` or `[::1]` are refused with 403.

## Limiting to collections

`--scope` limits the server to a collection and its subcollections, by key or
unique name; repeat it for more. Without the flag, `LABORO_MCP_SCOPE` takes a
comma-separated list. An unknown or ambiguous name stops the start.

```bash
laboro mcp --scope Thesis --scope "Reading group"
```

Every tool and resource then sees only the items in those collections (child
items with their parent): others answer as not found, and collections are
listed from the scoped ones down. New items and collections go into the first
scoped collection unless the call names others in scope; a write never removes
an item's last scoped collection or moves the scoped collections. Semantic
search also drops items that left the scope since the last `laboro index sync`;
items added since then are found after it. The CLI commands are not limited.

## Tools

The server sends usage instructions to the client on initialize, so the model
knows when to prefer which tool.

### Read tools

| Tool | Does |
|---|---|
| `zotero_semantic_search` | Searches the indexed PDF passages (or papers) with a configured retrieval profile: by meaning, exact words, or both. See [Search](search.md#zotero_semantic_search). Needs `laboro index sync` to have run. |
| `zotero_search_items` | Zotero's own item search, with filters and sorting; pages by `offset` and `limit` (at most 100) and returns `total` and `next_offset`. |
| `zotero_get_items` | Many items by key in one call, with optional expansions (full fields, notes, attachment records, Zotero full text). |
| `zotero_list_collections` | The whole collection tree (key, name, item count, subcollections), or the subtree of `parent`. |
| `zotero_list_tags` | Tags, with filters; pages like the search. |
| `zotero_read_document` | One part of a PDF attachment (`outline`, `section`, `pages`, `figures`, `document`, `fulltext`), or any `laboro://` URI. See [Reading documents](#reading-documents). |

Search results and `zotero_get_items` summarize each item: key, citation key,
title, creators, year, type, DOI, collections (key and name), tags, its PDF attachments (with
the page count and outline URI when the PDF is extracted) and its
`zotero://select` link. `include.fields` adds all of the item's Zotero fields
(`true`) or only the ones named (`["volume", "pages"]`).

Reads go to the local Zotero API first and fall back to the authenticated web
API when needed.

### Write tools

| Tool | Does |
|---|---|
| `zotero_write_items` | Batch item changes: create, patch, trash, notes, tags, relations, collection membership. |
| `zotero_write_collections` | Batch collection changes: create, rename, reparent, trash. |
| `zotero_write_attachments` | Batch attachment operations: attach a file, replace a file, trash. |

They write where every Laboro write goes (see [below](#where-writes-go)):
through the local API of a running Zotero 10, so changes appear at once, and
through the [Zotero web API](https://www.zotero.org/support/dev/web_api/v3/start)
otherwise. The instructions the server sends tell the model to use the write
tools only when asked.

### Translation tools

| Tool | Does |
|---|---|
| `zotero_lookup_identifier` | Looks up DOIs, ISBNs, PMIDs and arXiv IDs with Zotero's translators and checks the library for duplicates; with `add: true` it creates the new items and attaches open-access PDFs. |
| `zotero_enrich_items` | Fills empty fields of library items from their identifiers and lists conflicts; with `apply: true` it writes them and attaches open-access PDFs to items without one. |

Both preview unless asked to write and need the
[translation server](items.md#the-translation-server). Their writes go where
all writes go (below); see also [Adding and enriching items](items.md#where-the-writes-go).

### Where writes go

Every write (the write tools, the translation tools and `laboro item add|enrich
--apply`) goes to the **local API** of a running Zotero 10 or later when it can
write, and to the **web API** otherwise. The choice is made once, before the
first write of a tool call or command; one operation never switches between the
two, and a failed write is never retried through the other.

The first local write asks for permission: Zotero shows a dialog naming Laboro,
and the tool call or command waits while it is open (up to five minutes).

- **Always Allow** stores a key for this Zotero installation (in
  `zotero-local-keys.json` in the [cache directory](configuration.md#the-cache-directory),
  readable only by you; it is never printed or logged).
- **Allow** permits this one tool call or command.
- **Deny** ends it with an error that names the web override; nothing is
  written, not through the web API either.

`laboro zotero authorize` asks ahead of time, without writing anything, so the
first write does not wait for you; `laboro zotero authorize --forget` deletes the
stored key of the running Zotero. When Zotero revokes a stored key, the next
write asks again.

The web API needs an API key with write access, created at
[zotero.org/settings/keys](https://www.zotero.org/settings/keys), in the
variable named by `[zotero].api_key_env` (default `ZOTERO_API_KEY`), and
`[zotero].library_id` set to your numeric user ID shown on the same page (or a
group ID with `library_type = "groups"`). Its changes reach Zotero desktop with
the next sync. When a local Zotero runs but cannot write (older than version
10, or a different installation than at startup), the result says why the web
API wrote instead.

Where writes go is set by, in this order:

1. `--write-backend auto|local|web` on `laboro mcp` (for the whole session) or on
   `laboro item add|enrich`;
2. `[zotero].write_backend` in the [configuration](configuration.md);
3. `auto`: local when it can write, the web API otherwise.

`local` never writes through the web API, `web` never through the local API.
The model never chooses: the tools have no such parameter.

Item and collection versions are counted separately by the local and the web
API. Every write result names the API that wrote it (`context.source`:
`local-api` or `web-api`), and a version conflict carries the current version in
that API, so a retry reads the version from there.

## Resources

The server also serves MCP resources, which a client reads with
`resources/read` and a model with `zotero_read_document` (`uri`):

| URI | Content |
|---|---|
| `laboro://docs/semantic/retrieval-profiles` | the configured retrieval profiles: index, vectors, fusion, rerank, what a hit is, cost |
| `laboro://docs/semantic/point-schema` | the payload fields of chunk, element and document points, and which are indexed |
| `laboro://docs/semantic/filtering` | the `filter` of `zotero_semantic_search`: structure, fields, conditions, examples and caveats |
| `laboro://search/facets/{field}{?profile}` | the values of a keyword or integer filter field (`tags`, `collections`, `item_type`, `year`, ...) in a profile's index, with counts: papers when the index has document points, else passages |
| `laboro://docs/zotero/item-types` | Zotero item types |
| `laboro://docs/zotero/item-types/{item_type}/fields` | the fields and creator types of one item type |
| `laboro://items/{item_key}/abstract` | an item's abstract (`abstractNote`), from Zotero |
| `laboro://attachments/{attachment_key}/sections` | the outline: sections with pages, sizes and counts of images, tables and equations; no body text |
| `laboro://attachments/{attachment_key}/sections/{section}` | one section by position (`2.3`): its own text, then its subsections' summaries |
| `laboro://attachments/{attachment_key}/pages/{page}` | one page as Markdown |
| `laboro://attachments/{attachment_key}/figures` | every figure and table: page, caption and image URI |
| `laboro://attachments/{attachment_key}/document` | an attachment's extracted text as Markdown |
| `laboro://attachments/{attachment_key}/fulltext` | Zotero's own full text of the attachment |
| `laboro://attachments/{attachment_key}/images/{name}` | an image extracted from the document |

Search hits list the image URIs of their passage in `resources` (and its pages, with `detail: full`) and
the section that holds it in `section`, and `zotero://` links that open the
item and its pages in Zotero desktop in `links` (see
[Zotero desktop links](search.md#zotero-desktop-links)). The attachment
resources read only the MinerU cache and never start an extraction: for a
document that is not there, run `laboro index sync --item <key>` first.

### Reading documents

A model reads a paper in layers and sees the cost of each step before it takes
it. `zotero_read_document` and the attachment resources return the same text,
and the tool also reads any resource by its `uri` (images as image content), so
clients that do not let the model read resources lose nothing.

1. A search hit names its section (`section`) and pages (`pages`); a
   document hit lists the item's PDFs with their outline URI (`attachments`).
2. The **outline** lists every section by its position in the heading tree
   (`2.3` is the third subsection of the second section; `0` is the text
   before the first heading, such as the title block and abstract), with the
   printed heading, the pages, the size in tokens (about characters / 4) and
   the number of images, tables and equations. It also gives the size of the
   whole document and of Zotero's own full text.
3. A **section** returns its own text and a summary line for each subsection;
   the model descends explicitly.
4. **Pages** come whole while they fit one response; `next_page` says where to
   go on. Only a page longer than a response is cut, and continues by `offset`.
5. **Figures** list every figure and table with its page, caption and image
   URI, without the body text.
6. The **document** (MinerU's Markdown) and Zotero's **full text** stay
   available when the whole paper is needed.

The tool's `content` is the text alone; `structuredContent` adds what was
read and where it continues.

The text is MinerU's Markdown, sliced: a section runs from its heading to the
next heading and a page from its first block to the next page's, so the
sections, like the pages, add up to the document. Image links point at the
image resources (`![](laboro://attachments/{key}/images/...)`). Headings are
nested as MinerU reports them, with the numbering of a heading (`2.1`) taking
precedence, the same way chunk heading paths are built. Positions follow the
cached extraction, so a re-extraction with other headings can renumber them.

Every read returns at most `[mcp].max_response_chars` characters (default
20000, see [Configuration](configuration.md)); the model cannot raise it. A
longer text is cut at a paragraph and ends with a notice that names the
continuation: `offset` for the tool (the returned `document.next_offset`), and
a `?offset=N` URI for resources, such as
`laboro://attachments/{key}/document?offset=19700`. Offsets count characters
of the part's whole text.

## Call log

To see what an agent asks for and gets back, run `laboro mcp --log-calls` or
set `[mcp].log_calls = true`. Every tool call and resource read is appended to
`<cache_dir>/mcp-calls.jsonl` as one JSON object:

| Field | |
| --- | --- |
| `timestamp`, `duration_ms` | when, and how long it took |
| `session`, `seq` | the HTTP session (or one per stdio run) and the call's number in it |
| `kind`, `name` | `tool` or `resource`; the tool name or the URI |
| `arguments`, `content`, `structured` | the call, what the model receives, the structured result |
| `is_error` | whether it failed |
| `bytes`, `tokens` | the result's size; tokens estimated as bytes / 4 |

The log holds library content. It stays on your machine; delete it when done.

```bash
L=~/Library/Caches/laboro/mcp-calls.jsonl     # see `laboro config path`
# Largest results per tool
jq -s 'group_by(.name) | map({name: .[0].name, calls: length, avg_tokens: (map(.tokens) | add / length), max_tokens: (map(.tokens) | max)}) | sort_by(-.max_tokens)' $L
# Each session's sequence of calls, to spot follow-up reads
jq -rs 'group_by(.session)[] | map(.name) | join(" → ")' $L
# Errors with their message
jq -c 'select(.is_error) | {name, arguments, error: .content}' $L
```
