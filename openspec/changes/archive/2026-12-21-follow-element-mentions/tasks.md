## 1. Chunking

- [x] 1.1 Table Markdown without repeated spans, with the column header after group rows (D1, nb7.8).
- [x] 1.2 Mentions in lists, without a period, and lettered equations (D3, nb7.12).
- [x] 1.3 Figures and tables mentioned in one chunk belong to it; their chunks follow it (D4, nb7.12, nb7.10).
- [x] 1.4 Mention windows per element (D5, nb7.12).
- [x] 1.5 `CHUNKER_VERSION` 7.

## 2. Enrichment

- [x] 2.1 `<mentions>` block in element prompts; prompt version 5 (D5).
- [x] 2.2 Windows end between paragraphs, rows or sentences; floats are markers in element prompts (D6, nb7.9).

## 3. Payload

- [x] 3.1 `repository` and `archiveID` in the parent allowlist; `publication` covers `repository` (D2, nb7.11).

## 4. Checks

- [x] 4.1 Review the pipeline and chunker snapshot diffs; unit tests per rule.
- [x] 4.2 `docs/chunking.md`, `just format`, clippy, the `ci` tests, `just docs-build`, `openspec validate --strict`.
