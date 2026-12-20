## 1. Surface

- [x] 1.1 One-line help for every command and argument; global options under their own heading; value docs out of `--help`.
- [x] 1.2 `--json` on `config path`, `index extract`, `index sync` and `index rebuild` (D1).
- [x] 1.3 Selection groups and `--since`/`--filter` value parsers: usage errors exit 2 (D3); parse tests.

## 2. Reference

- [x] 2.1 Generated `docs/cli.md` with the sync test (D4); exit codes and completions; nav entry.
- [x] 2.2 Docs (indexing, configuration), `CONTRIBUTING.md`, `ARCHITECTURE.md`.

## 3. Finish

- [x] 3.1 `cargo fmt`, clippy, `cargo nextest run --profile ci`, `just docs-build`, `openspec validate cli-surface --strict`.
