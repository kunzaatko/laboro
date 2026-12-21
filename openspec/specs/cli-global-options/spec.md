# cli-global-options Specification

## Purpose

The options every command shares: version, verbosity, quiet output and colours.

## Requirements

### Requirement: The CLI SHALL report its version
`laboro -V` and `laboro --version` SHALL print `laboro <version>`, the crate version, on stdout and exit successfully without loading configuration.

#### Scenario: Version flag
- **WHEN** the user runs `laboro --version`
- **THEN** stdout is `laboro <version>` and the exit status is zero

### Requirement: Verbosity SHALL raise Laboro's log level
Without options, logs SHALL show errors only. Each `-v` SHALL raise the level of Laboro's own logs by one step: warnings, info, debug, trace; other crates SHALL log at most warnings. When `RUST_LOG` is set it SHALL decide the filter alone. The options SHALL be global.

#### Scenario: Debug logs
- **WHEN** the user runs `laboro -vvv index sync --all` without `RUST_LOG`
- **THEN** Laboro's debug logs and other crates' warnings are written to stderr

### Requirement: Quiet SHALL leave only problems and results
`-q`/`--quiet` SHALL hide on stderr the configuration header, the live display, result rows that are not failures, notes, the summary and the spend lines. Errors, warnings, failed rows, prompts the user must act on and everything a command writes to stdout SHALL stay. `--quiet` SHALL conflict with `--verbose`.

#### Scenario: Quiet sync
- **WHEN** `laboro -q index sync --all` indexes three papers and one fails
- **THEN** stderr shows only the failed row and its error, and the exit status reports the failure

#### Scenario: Quiet dry run
- **WHEN** the user runs `laboro -q index sync --all --dry-run`
- **THEN** the plan is still written to stdout

### Requirement: Colours SHALL follow `--color`
`--color` SHALL take `auto`, `always` or `never` and apply to stdout, stderr and logs. `auto`, the default, SHALL colour a stream only when it is a terminal and `NO_COLOR` is unset; `always` and `never` SHALL override both.

#### Scenario: Colours into a pager
- **WHEN** the user runs `laboro --color always item list | less -R`
- **THEN** the listing on stdout is coloured although it is not a terminal

### Requirement: Styled output SHALL suit the terminal's background
When a stream is coloured for a terminal, Laboro SHALL ask the terminal for its background colour once and treat no answer as dark. On a light background, secondary text SHALL be a mid grey instead of dimmed (plain without 256 colours), and finished lines SHALL fade towards the background; on a dark one, secondary text SHALL stay dimmed.

#### Scenario: Light terminal
- **WHEN** `index status` runs in a terminal with a white background and 256 colours
- **THEN** its labels are 256-colour grey 242, not dimmed

#### Scenario: Piped output
- **WHEN** the output of `item list` is piped and stderr is not a terminal
- **THEN** the terminal is not asked and nothing is styled
