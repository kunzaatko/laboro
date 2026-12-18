---
icon: lucide/plug
---

# MCP clients

`laboro mcp` is an MCP server on stdio: the client starts it as a subprocess and
talks to it over stdin and stdout. Logs go to stderr. It reads the same
[configuration](configuration.md) as the `index` commands.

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
        "ZOTERO_API_KEY": "only needed for the write tools"
      }
    }
  }
}
```

- Add `"--config", "/path/to/config.toml"` before `"mcp"` in `args` for a
  non-default configuration.
- The `env` block passes environment variables, such as the API key variables
  named in the configuration or
  [`LABORO_CONFIG_DIR`](configuration.md#environment-variables) to select a
  configuration directory. Prefer your client's secret storage, if it has one,
  over writing keys into a plain file.

## Tools

The server sends usage instructions to the client on initialize, so the model
knows when to prefer which tool.

### Read tools

| Tool | Does |
|---|---|
| `zotero_semantic_search` | Searches the indexed PDF passages (or papers) with a configured retrieval profile: by meaning, exact words, or both. See [Search](search.md#zotero_semantic_search). Needs `laboro index sync` to have run. |
| `zotero_search_items` | Zotero's own item search, with filters, sorting and pagination. |
| `zotero_get_items` | One or more items by key, with optional expansions. |
| `zotero_list_collections` | Collections, with scope and pagination. |
| `zotero_list_tags` | Tags, with filters and pagination. |
| `zotero_get_attachment_content` | An attachment's metadata, full text, file reference or page text. |
| `ping` | Health check. |

Reads go to the local Zotero API first and fall back to the authenticated web
API when needed.

### Write tools

| Tool | Does |
|---|---|
| `zotero_write_items` | Batch item changes: create, patch, trash, notes, tags, relations, collection membership. |
| `zotero_write_collections` | Batch collection changes: create, rename, reparent, trash. |
| `zotero_write_attachments` | Batch attachment operations: attach a file, replace a file, trash. |

These tools write through the
[Zotero web API](https://www.zotero.org/support/dev/web_api/v3/start) and need:

- an API key with write access, created at
  [zotero.org/settings/keys](https://www.zotero.org/settings/keys), in the
  variable named by `[zotero].api_key_env` (default `ZOTERO_API_KEY`);
- `[zotero].library_id` set to your numeric user ID, shown on the same page (or
  a group ID with `library_type = "groups"`), instead of the local `"0"`.

Changes reach your Zotero desktop app with its next sync. The instructions the
server sends tell the model to use the write tools only when asked.

### Translation tools

| Tool | Does |
|---|---|
| `zotero_lookup_identifier` | Looks up DOIs, ISBNs, PMIDs and arXiv IDs with Zotero's translators and checks the library for duplicates; with `add: true` it creates the new items and attaches open-access PDFs. |
| `zotero_enrich_items` | Fills empty fields of library items from their identifiers and lists conflicts; with `apply: true` it writes them and attaches open-access PDFs to items without one. |

Both preview unless asked to write and need the
[translation server](items.md#the-translation-server). Their writes go to the
local API of a running Zotero 10, which asks you once for permission, and to
the web API otherwise; see [Adding and enriching items](items.md#where-the-writes-go).

## Resources

The server also serves MCP resources, which a client reads with
`resources/read`:

| URI | Content |
|---|---|
| `laboro://docs/semantic/retrieval-profiles` | the configured retrieval profiles: index, vectors, fusion, rerank, what a hit is, cost |
| `laboro://docs/semantic/point-schema` | the payload fields of chunk and document points, and which are indexed |
| `laboro://docs/semantic/filtering` | how each search filter maps to the payload, and pitfalls |
| `laboro://docs/zotero/item-types` | Zotero item types |
| `laboro://docs/zotero/item-types/{item_type}/fields` | the fields and creator types of one item type |
| `laboro://items/{item_key}/abstract` | an item's abstract (`abstractNote`), from Zotero |
| `laboro://attachments/{attachment_key}/document` | an attachment's extracted text as Markdown |
| `laboro://attachments/{attachment_key}/pages/{page}` | one page as Markdown |
| `laboro://attachments/{attachment_key}/images/{name}` | an image extracted from the document |

Search hits list the page and image URIs of their passage in `resources`, and
`zotero://` links that open the item and its pages in Zotero desktop in `links`
(see [Zotero desktop links](search.md#zotero-desktop-links)). The
attachment resources read only the MinerU cache and never start an extraction:
for a document that is not there, run `laboro index sync --item <key>` first.
