## 1. Links

- [ ] 1.1 Link builders (library part from the configured identity) with unit tests for user and group libraries.
- [ ] 1.2 `links` payload root; `parent_hash` covers it; payload snapshot updated.
- [ ] 1.3 Hits carry `links`; server instructions and point-schema docs explain them.
- [ ] 1.4 Verify on the test library that `?page=N` opens physical page N, including a PDF with roman-numbered front matter.

## 2. Resource scheme

- [ ] 2.1 `laboro://` for content and docs resources; parser rejects `zotero://`.
- [ ] 2.2 Docs site and server instructions updated.

## 3. Verification

- [ ] 3.1 Sync on an existing collection updates payloads without embedding calls.
- [ ] 3.2 `just format`, clippy, `just test`, `openspec validate --strict`.
