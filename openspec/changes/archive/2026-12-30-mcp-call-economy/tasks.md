## 1. Search hits

- [x] 1.1 Add `citationKey` to the parent allowlist; hits carry DOI and citation key
- [x] 1.2 Move item fields of hits to a top-level `items` map (MCP and `index search --json`)
- [x] 1.3 Report an unreachable Qdrant as retryable with what to start

## 2. Reading

- [x] 2.1 `zotero_read_document` content holds only the text
- [x] 2.2 Page-aware `pages` reads with a regression test for the lost tail
- [x] 2.3 `figures` part and resource
- [x] 2.4 Outline sizes in tokens only

## 3. Item results and schemas

- [x] 3.1 Opaque schemas for nested Zotero records; separate search item type
- [x] 3.2 `include.fields` takes a field list

## 4. Text and writes

- [x] 4.1 Cost signal on `limit`, response limit in the read description, instructions with the write workflow and filter fields
- [x] 4.2 Reject `set` with `add`/`remove` in `update_tags`
- [x] 4.3 Fix the `zotero-write-tools` Purpose
- [x] 4.4 Docs and snapshots; measure the tool list
