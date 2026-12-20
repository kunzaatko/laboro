## 1. Options

- [x] 1.1 Add `--version`, `-v`/`--verbose` (count), `-q`/`--quiet` and `--color` as global options of `Cli`
- [x] 1.2 Install tracing after parsing: `RUST_LOG` alone when set, else the level from `--verbose`
- [x] 1.3 Apply `--color` to `console` for both streams before anything is printed

## 2. Quiet

- [x] 2.1 Keep the quiet state in `delivery::output`; no live display when quiet
- [x] 2.2 The stderr reporter drops non-failure rows and notes when quiet
- [x] 2.3 Skip the header, summaries, spend lines and the HTTP listening note when quiet

## 3. Docs and checks

- [x] 3.1 Document the options in the docs; the bug report form asks for `--version` and `-vvv`
- [x] 3.2 Tests: verbosity to filter mapping, quiet reporter filtering; fmt, clippy, CI tests
