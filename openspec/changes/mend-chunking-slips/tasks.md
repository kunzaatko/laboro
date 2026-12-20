## 1. Chunking

- [x] 1.1 Equation numbers in text blocks tag their equation (D5, nb7.5).
- [x] 1.2 Blocks inside a figure's box are left out (D5, nb7.6 in part).
- [x] 1.3 Unmarked continuations join their paragraph (D3, nb7.3).
- [x] 1.4 The last sentence after an equation group leads into the next equation (D4, nb7.4).
- [x] 1.5 Front matter as one section with the title as text (D1, D2, nb7.1, nb7.2).
- [x] 1.6 `CHUNKER_VERSION` 6.

## 2. Enrichment

- [x] 2.1 No context note for front-matter chunks (D1).
- [x] 2.2 Element prompts mark the element in the context window; prompt version 4 (D6, nb7.7).

## 3. Checks

- [x] 3.1 Review the pipeline and chunker snapshot diffs; unit tests per rule.
- [x] 3.2 `docs/chunking.md`, `just format`, clippy, the `ci` tests, `just docs-build`, `openspec validate --strict`.
