## MODIFIED Requirements

### Requirement: Storage SHALL default to platform directories
`[storage].cache_dir` SHALL be optional and default to `<platform cache directory>/laboro` (`~/Library/Caches/laboro` on macOS, `$XDG_CACHE_HOME/laboro` or `~/.cache/laboro` on Linux). A non-empty `LABORO_CACHE_DIR` environment variable SHALL override both. The cache directory holds the MinerU result ZIPs, the enrichment cache and the index lock file.

#### Scenario: No storage namespace
- **WHEN** `[storage]` is absent and `LABORO_CACHE_DIR` is unset
- **THEN** the platform cache directory for `laboro` is used and created on first write

#### Scenario: Cache directory from the environment
- **WHEN** `LABORO_CACHE_DIR=/tmp/laboro-test` is set and the file sets `[storage].cache_dir`
- **THEN** `/tmp/laboro-test` is the cache directory

### Requirement: The configuration file SHALL be discovered in XDG and platform locations
Without `--config` and without `LABORO_CONFIG_DIR`, the application SHALL load the first existing file of:
1. `$XDG_CONFIG_HOME/laboro/config.toml`, or `~/.config/laboro/config.toml` when `XDG_CONFIG_HOME` is unset or empty;
2. `<platform configuration directory>/laboro/config.toml` (macOS: `~/Library/Application Support`).
If none exists, defaults and environment overrides apply. `--config PATH` SHALL bypass discovery and must be readable.

#### Scenario: Configuration in ~/.config on macOS
- **WHEN** `~/.config/laboro/config.toml` exists on macOS and `--config` is not given
- **THEN** that file is loaded

#### Scenario: Both locations exist
- **WHEN** both the XDG file and the platform file exist
- **THEN** the XDG file is loaded and the platform file is ignored

## ADDED Requirements

### Requirement: The configuration directory SHALL be selectable by environment
When `LABORO_CONFIG_DIR` is set and non-empty and `--config` is not given, the application SHALL load `$LABORO_CONFIG_DIR/config.toml` and search no other location; an absent file means defaults and environment overrides alone.

#### Scenario: Test profile selected by the environment
- **WHEN** `LABORO_CONFIG_DIR=~/laboro-test` is set and `~/.config/laboro/config.toml` also exists
- **THEN** `~/laboro-test/config.toml` is loaded and the file in `~/.config` is ignored

#### Scenario: Explicit file wins
- **WHEN** `LABORO_CONFIG_DIR` is set and `--config other.toml` is given
- **THEN** `other.toml` is loaded

### Requirement: Remote services SHALL have concurrency settings
`[mineru]` SHALL accept `concurrency` (MinerU tasks in flight, 1–64, default 2), `[embedding]` SHALL accept `concurrency` (requests in flight, 1–64, default 4) and `[enrichment]` SHALL accept `concurrency` (requests in flight, 1–64, default 4). They only change scheduling, never what is written, so they SHALL NOT be fingerprint inputs.

#### Scenario: Raising concurrency
- **WHEN** `[embedding].concurrency` changes from 4 to 16 and `index sync --all` runs
- **THEN** every attachment that was up to date is reported as unchanged

#### Scenario: Out of range
- **WHEN** `[mineru].concurrency = 0`
- **THEN** loading fails, naming `mineru.concurrency` and the accepted range
