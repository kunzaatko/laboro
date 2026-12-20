## Why

`laboro` lacks the options users expect of every command-line tool: `--version` is an error, logs can only be raised through `RUST_LOG`, progress and summaries cannot be silenced for scripts and cron jobs, and colours follow only the terminal and `NO_COLOR`. Bug reports need the version, and debugging needs logs without knowing the crate's target names.

## What Changes

- `-V`/`--version` prints `laboro <version>`.
- `-v`/`--verbose`, repeatable, raises Laboro's log level from errors to warnings, info, debug and trace; `RUST_LOG`, when set, still decides alone.
- `-q`/`--quiet` hides the configuration header, the live display, progress rows, notes and summaries on stderr. Errors, warnings, failed rows and every command's output on stdout stay. It conflicts with `--verbose`.
- `--color auto|always|never` decides colours on stdout and stderr, logs included; `auto` keeps today's terminal and `NO_COLOR` rule.
- All four are global: they are accepted before or after the subcommand.

## Capabilities

### New Capabilities
- `cli-global-options`: the version, verbosity, quiet and colour options shared by every command.

## Impact

- `src/delivery/cli.rs` (the options, tracing set-up after parsing, quiet checks at the header and summary prints), `src/delivery/output.rs` (the quiet and colour state, the reporter's filter), `src/delivery/mcp/server.rs` (the HTTP listening note), `src/lib.rs`.
- Docs: the options on the getting-started page; the bug report form asks for `laboro --version` and `-vvv` logs.
- No new dependencies.
