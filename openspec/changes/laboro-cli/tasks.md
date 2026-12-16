## 1. Rename

- [x] 1.1 Rename the crate, binary, library, test crate and test helper to `laboro`; update the MCP server name, `--help` text, snapshots, docs, justfile, CI, dist and cliff configuration, and the repository URL to `kunzaatko/laboro`. Keep `zotero_*` tool names and `zotero://` resource URIs.
- [x] 1.2 Add a README section on the name.

## 2. Configuration

- [x] 2.1 Implement configuration discovery (XDG, then platform directory) and the `laboro` cache directory; unit-test the candidate order with an injected environment.
- [x] 2.2 Add `config init` and `config path`; test that the `config init` output loads and equals the built-in defaults, and that every key of the grammar appears in it.

## 3. Status

- [ ] 3.1 Add Qdrant collection info (server version, existence, points, vector size, keyword index parameters).
- [ ] 3.2 Add `index status` with selectors, `--json`, per-section errors and a non-zero exit on any error; test the coverage arithmetic and the JSON shape.

## 4. Progress output

- [ ] 4.1 Add a CLI output module: header, progress display on terminals, line output otherwise, summary table.
- [ ] 4.2 Report stages from `extract` and `sync` (`extract`, `chunk`, `enrich n/m`, `embed`, `write`) through a progress callback that the domain code does not depend on for correctness.
- [ ] 4.3 Use it in `extract`, `sync`, `rebuild` and `eval`; keep the line format of the non-terminal output covered by tests.

## 5. Packaging and tooling

- [x] 5.1 Publish the crate to crates.io from a dist custom publish job; make the package build from its `.crate` (`cargo publish --dry-run`).
- [x] 5.2 Rename the Homebrew formula to `laboro` with a `formula_renames.json` entry in the tap.
- [ ] 5.3 Run Qdrant and MinerU in one Podman pod; keep the native `mineru-serve` recipe.
- [ ] 5.4 Remove the unused `gen-schema` recipe; convert the ARCHITECTURE diagram to Mermaid.
