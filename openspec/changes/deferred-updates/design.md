## Context

Sync classifies each (attachment, index) as index, reindex, update-metadata or unchanged. A reindex is caused by a fingerprint change: a configuration change, a Laboro version that changes chunking or payloads, or a changed PDF.

## Decisions

- **Deferral is decided by trying, not by predicting.** An outdated attachment runs in cache-only mode: the MinerU result, enrichment outputs and embeddings must all be cached. The first miss defers the attachment before any request is sent. Predicting misses would mean chunking and composing anyway.
- **Unit of deferral:** an (attachment, index). Enrichment is shared by indexes with the same chunking, so it runs cache-only only when all of them do. An attachment new to one index pays for its enrichment, and another index re-indexes from it for free.
- **Deferred attachments keep their points.** Their parent metadata is refreshed when it changed, which needs no model request. Their stale-point cleanup waits for the re-index.
- **Document points are never deferred.** One request per item, and they carry the item's own metadata edits.
- **Embedding space.** Points of different embedding models in one vector cannot be compared with one query vector. `index.space` hashes, per index, the names of its attachment-level dense vectors with each endpoint's identity and `document_prefix`. An indexed attachment whose stored space differs marks the index as changed; without `--update` the index's attachments are skipped and the run fails with a message, so new attachments do not mix spaces either. Points without `index.space` (written before) count as unchanged. A `cache_as` alias keeps the space, since the identity uses it.
- **Cost estimate.** Sync reports the deferred count and points to `index status`, which estimates the cost of what is left from recorded usage per page; after a sync, what is left is exactly the deferred and new attachments.
- **`rebuild`** clears its selection first, so every selected attachment is new to it and nothing is deferred.
