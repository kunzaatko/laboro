## 1. Chunking

- [x] 1.1 Table Markdown without repeated spans, with the column header after group rows (D1, nb7.8).
- [x] 1.2 `CHUNKER_VERSION` 7.

## 2. Payload

- [x] 2.1 `repository` and `archiveID` in the parent allowlist; `publication` covers `repository` (D2, nb7.11).

## 3. Checks

- [ ] 3.1 Review the pipeline and chunker snapshot diffs; unit tests per rule.
- [ ] 3.2 `docs/chunking.md`, `just format`, clippy, the `ci` tests, `just docs-build`, `openspec validate --strict`.
