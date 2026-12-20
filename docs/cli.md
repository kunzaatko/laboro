# CLI reference

Every command and argument of `laboro`, as `laboro COMMAND --help` prints them.
The global options (`--config`, `-v`, `-q`, `--color`) work with every command.

## Output and exit status

Results go to stdout; the configuration header, progress, notes and summaries go
to stderr. Every command that prints results takes `--json`, which prints them
as one JSON value on stdout: `config path`, `index extract`, `index sync`,
`index rebuild`, `index eval`, `index search`, `index status`, `item add`,
`item enrich`, `item list` and `usage`, dry runs included.

On a terminal with colours, `http(s)://` and `zotero://` URLs are clickable
links (OSC 8). Terminals without support show them as plain text. Laboro asks
the terminal for its background colour once: on a light one, secondary text is
a mid grey instead of dimmed.

| Status | Meaning |
| --- | --- |
| 0 | Success. |
| 1 | An error, or a failed target, item or report section (the others still ran). |
| 2 | A usage error: an unknown, missing or invalid argument. |

## Shell completions

`laboro` serves its own completions through clap's `COMPLETE` protocol; there is
no `completions` command. Source them from your shell's startup file:

```bash
source <(COMPLETE=bash laboro)                              # ~/.bashrc
source <(COMPLETE=zsh laboro)                               # ~/.zshrc
COMPLETE=fish laboro | source                               # ~/.config/fish/config.fish
```

<!-- Generated from src/delivery/cli.rs: UPDATE_CLI_DOCS=1 cargo nextest run cli_reference -->

## `laboro`

Zotero research workflows over MCP, with a semantic index of your library's PDFs

```text
Usage: laboro [OPTIONS] <COMMAND>
```

| Command | Description |
| --- | --- |
| `mcp` | Serve MCP over stdio or loopback HTTP |
| `index` | Manage the semantic index |
| `item` | Add library items and fill their metadata |
| `config` | Create and locate the configuration file |
| `zotero` | Manage access to the running Zotero |
| `usage` | Sum the usage log: requests, tokens and costs |

| Argument | Description |
| --- | --- |
| `--config <PATH>` | Configuration file (default: see `laboro config path`) |
| `-v, --verbose...` | More logs on stderr: -v warnings, -vv info, -vvv debug, -vvvv trace |
| `-q, --quiet` | Only problems and results: no header, progress or summary |
| `--color <WHEN>` | When to use colours (`auto`, `always`, `never`; default `auto`) |

## `laboro mcp`

Serve MCP over stdio or loopback HTTP

```text
Usage: laboro mcp [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--transport <TRANSPORT>` | Transport; overrides `[mcp].transport` (`stdio`, `http`) |
| `--bind <ADDR>` | Loopback address for HTTP, e.g. `127.0.0.1:23120`; overrides `[mcp].bind` |
| `--scope <COLLECTION>...` | Limit the server to this collection (key or unique name) and its subcollections; repeatable. Default: `LABORO_MCP_SCOPE` (comma-separated) |
| `--write-backend <BACKEND>` | Where writes go; overrides `[zotero].write_backend` (`auto`, `local`, `web`) |

## `laboro index`

Manage the semantic index

```text
Usage: laboro index [OPTIONS] <COMMAND>
```

| Command | Description |
| --- | --- |
| `extract` | Extract PDFs through MinerU into the cache |
| `sync` | Index the selection and remove what is in the trash; with `--all`, also what left the library |
| `rebuild` | Re-index the selection, recreating collections whose layout changed |
| `eval` | Measure retrieval quality on a query file |
| `search` | Search with a retrieval profile |
| `status` | Report configuration, services, coverage and caches |
| `migrate` | Carry cached enrichment answers to the 0.21 chunking (one-time; no model calls) |

### `laboro index extract`

Extract PDFs through MinerU into the cache

```text
Usage: laboro index extract [OPTIONS] <--collection <NAME_OR_KEY>...|--item <TITLE_OR_KEY>...|--all>
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--dry-run` | Show the plan; write nothing |
| `--json` | Print JSON |

### `laboro index sync`

Index the selection and remove what is in the trash; with `--all`, also what left the library

```text
Usage: laboro index sync [OPTIONS] <--collection <NAME_OR_KEY>...|--item <TITLE_OR_KEY>...|--all>
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--dry-run` | Show the plan; write nothing |
| `--json` | Print JSON |
| `--index <NAME>...` | Only these indexes (default: all) |
| `--force` | Allow large deletions and recreating a collection |
| `--update` | Also re-index outdated attachments that need model requests |

### `laboro index rebuild`

Re-index the selection, recreating collections whose layout changed

```text
Usage: laboro index rebuild [OPTIONS] <--collection <NAME_OR_KEY>...|--item <TITLE_OR_KEY>...|--all>
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--dry-run` | Show the plan; write nothing |
| `--json` | Print JSON |
| `--index <NAME>...` | Only these indexes (default: all) |
| `--force` | Allow large deletions and recreating a collection |

### `laboro index eval`

Measure retrieval quality on a query file

```text
Usage: laboro index eval [OPTIONS] --queries <FILE>
```

| Argument | Description |
| --- | --- |
| `--queries <FILE>` | TOML file of `[[query]]` tables |
| `--split <SPLIT>` | Which queries to run (`dev`, `test`, `all`; default `dev`) |
| `--limit <LIMIT>` | Hits per query, also the deepest rank counted (default `20`) |
| `--profile <NAME>...` | Profiles to measure (default: `[retrieval].default`) |
| `--all-profiles` | Measure every profile |
| `--json` | Print JSON |

### `laboro index search`

Search with a retrieval profile

```text
Usage: laboro index search [OPTIONS] <QUERY>
```

| Argument | Description |
| --- | --- |
| `<QUERY>` | Query text |
| `--profile <NAME>` | Retrieval profile (default: `[retrieval].default`) |
| `--limit <LIMIT>` | Hits to return (default `10`) |
| `--filter <JSON>` | Filter object as `zotero_semantic_search` takes it |
| `--json` | Print JSON |

### `laboro index status`

Report configuration, services, coverage and caches

```text
Usage: laboro index status [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--index <NAME>...` | Only these indexes (default: all) |
| `--tag` | Write the state tags to Zotero (needs `[tags].states`) |
| `--json` | Print JSON |

### `laboro index migrate`

Carry cached enrichment answers to the 0.21 chunking (one-time; no model calls)

```text
Usage: laboro index migrate [OPTIONS] <--collection <NAME_OR_KEY>...|--item <TITLE_OR_KEY>...|--all>
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--dry-run` | Show the plan; write nothing |
| `--json` | Print JSON |

## `laboro item`

Add library items and fill their metadata

```text
Usage: laboro item [OPTIONS] <COMMAND>
```

| Command | Description |
| --- | --- |
| `add` | Add items by DOI, ISBN, PMID or arXiv ID |
| `enrich` | Fill empty fields of items from their identifiers |
| `list` | List items: all, or the selected ones |

### `laboro item add`

Add items by DOI, ISBN, PMID or arXiv ID

```text
Usage: laboro item add [OPTIONS] <IDENTIFIER>...
```

| Argument | Description |
| --- | --- |
| `<IDENTIFIER>...` | DOIs, ISBNs, PMIDs or arXiv IDs: bare, prefixed or as URLs |
| `--apply` | Write the items and attach open-access PDFs; else only preview |
| `--allow-duplicate` | Also add identifiers the library already holds |
| `--collection <KEY>...` | Add the items to these collections (keys) |
| `--tag <TAG>...` | Tag the added items |
| `--refresh` | Ignore cached translation server answers |
| `--json` | Print JSON |
| `--write-backend <BACKEND>` | Where writes go; overrides `[zotero].write_backend` (`auto`, `local`, `web`) |

### `laboro item enrich`

Fill empty fields of items from their identifiers

```text
Usage: laboro item enrich [OPTIONS] <IDENTIFIER|--collection <NAME_OR_KEY>...|--item <TITLE_OR_KEY>...|--all>
```

| Argument | Description |
| --- | --- |
| `<IDENTIFIER>...` | Items by DOI, ISBN, PMID or arXiv ID |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--apply` | Write the fields and attach open-access PDFs; else only preview |
| `-i, --interactive` | Review each item before writing it (needs a terminal) |
| `--refresh` | Ignore cached translation server answers |
| `--json` | Print JSON |
| `--write-backend <BACKEND>` | Where writes go; overrides `[zotero].write_backend` (`auto`, `local`, `web`) |

### `laboro item list`

List items: all, or the selected ones

```text
Usage: laboro item list [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--collection <NAME_OR_KEY>...` | Collections, with subcollections, by name or key |
| `--item <TITLE_OR_KEY>...` | Items by key, citation key or exact title |
| `--all` | The whole library |
| `--json` | Print JSON: the items' Zotero `data` objects |

## `laboro config`

Create and locate the configuration file

```text
Usage: laboro config [OPTIONS] <COMMAND>
```

| Command | Description |
| --- | --- |
| `init` | Print a commented default configuration |
| `path` | Print the configuration file and the cache directory |
| `check` | Load the configuration without contacting services |

### `laboro config init`

Print a commented default configuration

```text
Usage: laboro config init [OPTIONS]
```

### `laboro config path`

Print the configuration file and the cache directory

```text
Usage: laboro config path [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--json` | Print JSON |

### `laboro config check`

Load the configuration without contacting services

```text
Usage: laboro config check [OPTIONS]
```

## `laboro zotero`

Manage access to the running Zotero

```text
Usage: laboro zotero [OPTIONS] <COMMAND>
```

| Command | Description |
| --- | --- |
| `authorize` | Ask Zotero for a local API key for writes and store it |

### `laboro zotero authorize`

Ask Zotero for a local API key for writes and store it

```text
Usage: laboro zotero authorize [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--forget` | Delete the stored key instead |

## `laboro usage`

Sum the usage log: requests, tokens and costs

```text
Usage: laboro usage [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--since <DATE>` | Only entries from this date (YYYY-MM-DD, UTC) or RFC 3339 time on |
| `--json` | Print JSON |

<!-- End of the generated reference -->
