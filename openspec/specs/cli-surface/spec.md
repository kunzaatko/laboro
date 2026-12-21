# cli-surface Specification

## Purpose

The shape of the command line: brief help, JSON output, exit statuses and the generated reference.

## Requirements

### Requirement: Help texts SHALL be brief
Every command's `about` and every argument's help SHALL be one short line; details SHALL live in the documentation. Global options SHALL be listed under their own heading in every command's help.

#### Scenario: Help of an index command
- **WHEN** a user runs `laboro index sync --help`
- **THEN** each argument takes one line, and `--config`, `--verbose`, `--quiet` and `--color` appear under "Global Options"

### Requirement: Result-printing commands SHALL offer JSON
`config path`, `index extract|sync|rebuild|eval|search|status`, `item add|enrich|list` and `usage` SHALL accept `--json` and then print one JSON value on stdout, with rows, notes and progress on stderr and no configuration header; `extract`, `sync` and `rebuild` also with `--dry-run`. `config init`, `mcp` and `zotero authorize` SHALL NOT take `--json`.

#### Scenario: Dry run as JSON
- **WHEN** a user runs `laboro index sync --all --dry-run --json`
- **THEN** stdout holds one object with `dry_run: true`, the `summary` counts and `usage`, and the plan rows are on stderr

#### Scenario: Paths as JSON
- **WHEN** a user runs `laboro config path --json` without a configuration file
- **THEN** stdout holds `config_file: null`, the `candidates` looked at and the `cache_dir`

### Requirement: Index JSON outputs SHALL reuse their summaries
`index sync|rebuild --json` SHALL print `dry_run`, `summary` (the counts of the totals line, `_` for `-`) and `usage`. `index extract --json` SHALL print `results` (per target: keys, title, status, message), or with `--dry-run` `targets` (the plan rows' labels, file names without paths), and a `summary` of the totals line's counts.

#### Scenario: Extraction results
- **WHEN** `laboro index extract --item ABCD1234 --json` extracts one attachment
- **THEN** stdout holds one result with status `extracted` and a summary with `extracted: 1`

### Requirement: Exit statuses SHALL be 0, 1 or 2
Every command SHALL exit 0 on success; 1 on an error or when a target, item or report section failed, the others still processed; and 2 on a usage error, detected before the configuration is loaded: an unknown, missing or invalid argument, no selection for `index extract|sync|rebuild` or `item enrich`, or an invalid `--since` or `--filter`.

#### Scenario: Missing selection
- **WHEN** a user runs `laboro index sync --index main`
- **THEN** the command names the missing `--collection`, `--item` or `--all` and exits 2 without loading the configuration

#### Scenario: Partial failure
- **WHEN** one of ten attachments fails during `laboro index sync --all`
- **THEN** the other nine are written and the command exits 1

### Requirement: The CLI reference SHALL be generated from the parser
`docs/cli.md` SHALL hold a section per command, generated from the clap parser: its usage line, about, subcommands and arguments with possible values and defaults. A unit test SHALL fail when the file differs and rewrite it with `UPDATE_CLI_DOCS=1`. Shell completions SHALL be served only through clap's `COMPLETE` environment protocol.

#### Scenario: A changed help text
- **WHEN** a contributor changes an argument's help and runs the unit tests
- **THEN** the reference test fails until `UPDATE_CLI_DOCS=1` regenerates `docs/cli.md`

### Requirement: URLs SHALL be terminal hyperlinks
On a terminal with colours, each `http://`, `https://` and `zotero://` URL a command prints SHALL be an OSC 8 hyperlink whose target and text are the URL, without trailing sentence punctuation. Output that is not styled SHALL contain no hyperlink sequences, and a line shortened to the terminal width SHALL keep its link's whole URL.

#### Scenario: A search hit on a terminal
- **WHEN** `laboro index search` prints a hit's `zotero://open-pdf/…` link to a terminal
- **THEN** the link opens that page in Zotero when clicked

#### Scenario: Piped output
- **WHEN** the same command's output is piped
- **THEN** the URL is plain text

### Requirement: Argument values SHALL complete from local state
Shell completion SHALL offer Zotero keys for `--item`, `--collection` and `--scope`, with titles or collection paths as descriptions, or titles and collection names when the value starts with a quote, and tags for `--tag`, read from the library map in the cache directory, and index and profile names for `--index` and `--profile` from the configuration (`--config` on the line, else the default). Completion SHALL make no Zotero request and SHALL offer no keys before the map exists.

#### Scenario: Completing an item before and after a listing
- **WHEN** a user completes `laboro index sync --item` with no library map, then runs `laboro item list --all` and completes again
- **THEN** the first completion offers nothing and the second offers the library's item keys with their titles

#### Scenario: Completing a quoted title
- **WHEN** a user completes `laboro index sync --item "Struct`
- **THEN** the titles starting with "Struct" are offered, each with its key

### Requirement: Library listings SHALL update the library map
Every item, collection or tag listing the CLI or MCP server reads SHALL update `<cache_dir>/library/<library>.json`, with the tags of listed items: a whole-library listing replaces that part of the map, a partial listing adds to it, and trashed collections are left out. The map SHALL be only a cache: a failed write SHALL not fail the command.

#### Scenario: A collection listing
- **WHEN** `laboro item list --collection Thesis` lists the collection's items
- **THEN** their keys and titles are added to the map, and the library's collections replace the map's collections
