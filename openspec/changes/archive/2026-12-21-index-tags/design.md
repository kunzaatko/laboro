## Decisions

### D1 Configuration
```toml
[tags]
exclude = "laboro-exclude"           # items and attachments with this tag are not indexed
states = false                       # tag items with their state per index, e.g. laboro-indexed:main
indexed = "laboro-indexed"
reindex = "laboro-reindex"
stale_metadata = "laboro-stale-metadata"
not_indexed = "laboro-not-indexed"
failed = "laboro-failed"
```
The table is optional; the state names must be distinct, non-empty and differ from `exclude`.

### D2 Exclusion
Planning drops parents carrying the exclusion tag (with their attachments and document point) and attachments carrying it. Their keys join the trashed keys as withdrawn keys with the reason `excluded`, so every sync removes their points whatever its selection, and `index status` counts them. An `--item` selector naming an excluded item resolves to nothing to index.

### D3 States per item and index
A target's state in an index is its planned action: `Index` → not indexed, `Reindex` → reindex, `UpdateMetadata` → stale metadata, `Unchanged` → indexed; an unavailable attachment → failed. After a sync, a target written successfully is indexed and one whose index failed is failed. A document point contributes the same way (written → indexed; to write → not indexed, or reindex when one exists). An item's state in an index is the least finished of its targets: failed, not indexed, reindex, stale metadata, indexed. An item with no target in an index gets no tag for it.

### D4 Writing tags
Only items of the run's listing are tagged (the selection). The desired tags are `<state>:<index>` for each index the run covers. Laboro's tags on an item are those starting with one of the five state names followed by `:`; tags for indexes the run does not cover are kept. A write happens only when the set changes: one PATCH of `tags`, keeping the user's tags and their types, with laboro's tags as automatic tags (type 1), conditioned on the version the listing read. A conflict or failure is a warning; the next run retries. Excluded items lose their state tags. Writes go through the configured write backend (local first). A dry run writes nothing.

### D5 Payload
The parent projection drops laboro's state tags from `tags`, so a tag write does not change `index.parent_hash`.

## Risks

- The first run with state tags on modifies every item in the selection, and Zotero syncs those changes to the web library.
- Through the web API backend, many single-item PATCHes can hit rate limits; failures are warnings and the next run continues.
