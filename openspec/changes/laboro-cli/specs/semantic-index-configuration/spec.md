## MODIFIED Requirements

### Requirement: Storage SHALL default to platform directories
`[storage].cache_dir` SHALL be optional and default to `<platform cache directory>/laboro` (`~/Library/Caches/laboro` on macOS, `$XDG_CACHE_HOME/laboro` or `~/.cache/laboro` on Linux). The cache directory holds the MinerU result ZIPs, the enrichment cache and the index lock file.

#### Scenario: No storage namespace
- **WHEN** `[storage]` is absent
- **THEN** the platform cache directory for `laboro` is used and created on first write

## ADDED Requirements

### Requirement: The configuration file SHALL be discovered in XDG and platform locations
Without `--config`, the application SHALL load the first existing file of:
1. `$XDG_CONFIG_HOME/laboro/config.toml`, or `~/.config/laboro/config.toml` when `XDG_CONFIG_HOME` is unset or empty;
2. `<platform configuration directory>/laboro/config.toml` (`~/Library/Application Support/laboro/config.toml` on macOS).
If none exists, configuration resolves from defaults and environment overrides alone. `--config PATH` SHALL bypass discovery and require the file to be readable.

#### Scenario: Configuration in ~/.config on macOS
- **WHEN** `~/.config/laboro/config.toml` exists on macOS and `--config` is not given
- **THEN** that file is loaded

#### Scenario: Both locations exist
- **WHEN** both the XDG file and the platform file exist
- **THEN** the XDG file is loaded and the platform file is ignored

### Requirement: The CLI SHALL print a default configuration
`laboro config init` SHALL print to stdout a complete configuration in which every namespace and key appears with its default value or, where there is no default, a commented placeholder and an explanation. `[embedding]`, which has no default model, SHALL hold the recommended local setup (Ollama with `qwen3-embedding:0.6b`). The printed text SHALL load without error as the only configuration file, and SHALL contain no secrets. It SHALL NOT write files.

#### Scenario: Instantiating a configuration
- **WHEN** a user runs `laboro config init > ~/.config/laboro/config.toml`
- **THEN** the next command loads that file without error, resolves every other namespace to the built-in defaults, and can index with a local Ollama

#### Scenario: Configuration sample stays current
- **WHEN** a configuration key is added, removed or its default changes
- **THEN** a test fails until the `config init` output reflects it

### Requirement: The CLI SHALL show the configuration location
`laboro config path` SHALL print the configuration file that discovery selects, or the candidates when none exists, and the resolved cache directory.

#### Scenario: No configuration file
- **WHEN** no candidate file exists and `--config` is not given
- **THEN** it prints both candidate paths and the default cache directory
