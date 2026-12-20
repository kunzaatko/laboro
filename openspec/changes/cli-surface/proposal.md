## Why

The CLI grew command by command. Its help texts run to several sentences, some result-printing commands have no `--json` (`config path`, `index extract`, `index sync`, `index rebuild`), and some usage errors (no selection, a bad `--since` or `--filter`) exit 1 after loading the configuration, like failures, instead of 2 as every other usage error does. There is no reference of all commands in the documentation.

## What Changes

- **Brief help.** Every command `about` and argument help is one short line; detail stays in the guides. Global options get their own help heading.
- **`--json`** on `config path`, `index extract`, `index sync` and `index rebuild` (dry runs included), printing one JSON value on stdout from existing types: the sync `Summary` counts and the run's `usage`, extraction outcomes and plan rows, the config and cache paths.
- **Exit status 2 for usage errors** the parser can see: a missing selection for `extract`, `sync`, `rebuild` and `item enrich`, and invalid `--since` or `--filter` values. 0 is success; 1 an error or a failed target, item or section.
- **`docs/cli.md`**: a reference generated from the clap parser, kept current by a unit test (`UPDATE_CLI_DOCS=1` rewrites it), with the exit codes and the `COMPLETE` shell completion setup.

## Capabilities

### New Capabilities
- `cli-surface`: help brevity, `--json` coverage, exit statuses and the generated reference.

## Impact

`src/delivery/cli.rs`, `src/delivery/output.rs` and `src/config/grammar.rs` (value docs out of `--help`), `src/semantic/{sync,extract}.rs` (serialisable summary and outcomes), `docs/cli.md`, `zensical.toml`, docs (indexing, configuration), `CONTRIBUTING.md`, `ARCHITECTURE.md`. Scripts that tested exit 1 for a missing selection or a bad `--since`/`--filter` see 2. No new dependency.
