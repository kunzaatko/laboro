## Context

A brevity and consistency pass over the CLI before it is documented as a reference.

## Decisions

### D1. JSON from existing types

`index sync|rebuild --json` prints `{dry_run, summary, usage}`: `summary` is the sync `Summary` serialised with the names of its totals line (`_` for `-`), `usage` the report `index search --json` already prints. `index extract --json` prints `{results, summary}` with the `TargetOutcome`s, or with `--dry-run` `{targets, summary}` with the plan rows under the labels of the text plan (file names only, never local paths). `config path --json` prints `{config_file, exists, candidates, cache_dir}`. With `--json`, rows and notes go to stderr, so stdout holds one JSON value.

### D2. No `--json` where it adds nothing

`config init` prints TOML, `mcp` serves a protocol, and `zotero authorize` is an interactive one-off whose outcome is one sentence and the exit status.

### D3. Usage errors in the parser

A required argument group (`--collection`, `--item`, `--all`; plus identifiers for `item enrich`) and value parsers for `--since` and `--filter` make clap reject these before any configuration is loaded, with exit 2. The runtime checks stay as a backstop for empty values (`--item ""`).

### D4. Generated reference

A test-only function walks `Cli::command()` and renders a section per command (about, usage line, subcommands, arguments with values and defaults). It replaces the part of `docs/cli.md` between two marker comments; the prose above (exit codes, completions) is hand-written. The test fails when the file differs and rewrites it with `UPDATE_CLI_DOCS=1`. Shell completions stay with clap's `COMPLETE` environment protocol; there is no `completions` subcommand.
