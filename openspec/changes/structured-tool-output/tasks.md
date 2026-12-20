## 1. Structured output

- [x] 1.1 Declare `outputSchema` on every tool from its result type
- [x] 1.2 Return results as `structuredContent` with one JSON text copy
- [x] 1.3 Carry `zotero_read_document`'s text as `document.text`, and as Markdown after the JSON copy
- [x] 1.4 Check tool results against their output schemas in tests; accept the tool-surface snapshots
