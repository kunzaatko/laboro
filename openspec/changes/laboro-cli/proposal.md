## Why

The binary does more than serve MCP: it parses, chunks, embeds and evaluates a library index. Its name, `zotero-mcp`, undersells that, and its command-line experience lags behind:
- index commands print bare log lines with no sense of overall progress or of the configuration they run against;
- there is no way to see how much of the library is indexed without a dry run;
- a new user has to copy the configuration sample out of the README;
- on macOS the configuration lives under `~/Library/Application Support/dev.zotero-mcp.zotero-mcp/`, where users of command-line tools do not look.

## What Changes

- **Rename to `laboro`** (Latin "I work"). The crate, the binary, the test crate, the MCP server name and the default directories change. MCP tool names (`zotero_*`) and resource URIs (`zotero://`) keep their names, because they describe Zotero. **BREAKING:** the binary name and the default directories change.
- **Configuration discovery.** Without `--config`, the first existing file of `$XDG_CONFIG_HOME/laboro/config.toml` (default `~/.config/laboro/config.toml`) and the platform configuration directory (`~/Library/Application Support/laboro/config.toml` on macOS) is loaded. The cache defaults to `<platform cache dir>/laboro`.
- **`laboro config`** gains:
  - `config init`, which prints a complete, commented default configuration to stdout, so `laboro config init > ~/.config/laboro/config.toml` creates a working file;
  - `config path`, which prints the configuration file that would be loaded and the cache directory.
- **`laboro index status`** reports, read-only:
  - the configuration in use (file, Zotero library, Qdrant URL and collection, embedding model, MinerU URL and tier, search mode);
  - Qdrant: server version, whether the collection exists, points, vector size, keyword index state;
  - coverage of the library: PDF attachments in scope, how many are indexed and up to date, need re-indexing, need a metadata update, are not indexed, and points of attachments no longer in the library;
  - the MinerU result cache: entries and size.
  It accepts the sync selectors (default `--all`) and `--json`.
- **Progress output.** On a terminal, `extract`, `sync`, `rebuild` and `eval` show a header with the configuration in use, an overall progress bar with the current attachment and stage, one result line per attachment, and a summary table. When stderr is not a terminal, output stays line-oriented as today.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `semantic-index-configuration`: configuration discovery, cache directory name, `config init` and `config path`.
- `semantic-index-sync`: `index status`, and terminal progress output.

## Impact

- **Code:** `Cargo.toml` (both crates), `src/config/mod.rs`, `src/delivery/cli.rs`, a new CLI output module, `src/semantic/sync.rs` and `extract.rs` (progress events), `src/semantic/qdrant.rs` (collection info), the MCP server info, snapshots named after the crate.
- **Dependencies:** `indicatif` for progress bars; it handles terminal detection, redraw and multi-line output, which is far more than a small hand-written renderer.
- **Packaging:** the Homebrew formula becomes `laboro` with a rename entry for `zotero-mcp`; releases also publish the crate to crates.io through a dist publish job; the GitHub repository becomes `kunzaatko/laboro`.
- **Users:** move `~/Library/Application Support/dev.zotero-mcp.zotero-mcp/` to `~/.config/laboro/` (or `~/Library/Application Support/laboro/`) and `~/Library/Caches/dev.zotero-mcp.zotero-mcp/zotero-mcp/` to `~/Library/Caches/laboro/`; MCP client configurations must call `laboro mcp`.
