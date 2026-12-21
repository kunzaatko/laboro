## Why

`laboro index migrate` carried cached enrichment answers from the 0.20 chunking to the 0.21 one,
once. The libraries in use are migrated, so the command and the former chunker and prompts it
kept are dead weight.

## What Changes

- **BREAKING** `laboro index migrate` is removed, with the 0.20 chunker and prompts and the
  `migrated` flag of enrichment cache entries (existing entries still load).

## Impact

- Code: `src/semantic/enrich/legacy.rs` and `src/semantic/mineru/legacy.rs` deleted; the command
  in `src/delivery/cli.rs`.
- Docs: `docs/indexing.md`, `docs/cli.md`.
