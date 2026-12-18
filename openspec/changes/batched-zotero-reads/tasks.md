## 1. Reads

- [x] 1.1 Local listings without `limit`; page walk follows `Total-Results`.
- [x] 1.2 `ResolvedParentItem` carries prefetched child attachments tagged with their source; `resolve_attachment_metadata` uses them for the same source.
- [x] 1.3 `--all` groups child attachments from the item listing.
- [x] 1.4 Collections: tree from the collection listing; members and attachments from each collection's item listing.
- [x] 1.5 `resolve_parent_keys`: `itemKey` batches of 50, attachment parents batched, missing keys as 404 reads; driver falls back per key.
- [x] 1.6 `extract::plan` and `item list` resolve key selectors through the batch.

## 2. Verification

- [x] 2.1 Unit tests with mock servers asserting request counts for `--all`, collections and key batches, the fallback of a missing key, and unpaged local listings.
- [x] 2.2 Request counts on the test library through the counting proxy, before and after, recorded in the design.
- [x] 2.3 `just format`, clippy, `just test`, `openspec validate --strict`.
- [x] 2.4 The web client sends the API key on every request (reads failed with 403 on private libraries).
