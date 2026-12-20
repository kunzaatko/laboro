## 1. Removed keys

- [x] 1.1 Table of keys removed since 0.1.0 (path with `*` for table names, release, action) and the lookup over the merged configuration before strict parsing.
- [x] 1.2 `ConfigError::RemovedField`, one line: `KEY: removed in VERSION; ACTION`.
- [x] 1.3 Test: a removed key gives the removed-key error; an unknown key gives the unknown-field error.

## 2. `config check`

- [x] 2.1 `laboro config check`: honours `--config` and `LABORO_CONFIG_DIR`, prints `FILE: ok` (or `built-in defaults: ok`) or the error, exits non-zero on error.

## 3. Documentation and gates

- [x] 3.1 `docs/troubleshooting.md` in the navigation; `config check` in `docs/configuration.md`.
- [x] 3.2 `cargo fmt`, clippy, CI tests, `just docs-build`, `openspec validate config-check --strict`.
