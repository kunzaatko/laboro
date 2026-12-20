## Why

A configuration or Laboro update can make every indexed attachment outdated. Re-indexing them costs model requests for whatever the caches lack, so a routine `index sync` of a large library can spend money the user did not decide to spend.

## What Changes

- `index sync` re-indexes outdated attachments only when everything comes from the caches (MinerU result, enrichment outputs, embeddings). An outdated attachment that would need a request is deferred: its points stay, its parent metadata is refreshed, and the run reports it. New attachments are indexed as before.
- `index sync --update` re-indexes deferred attachments too, within the selection. `rebuild` always re-indexes its selection.
- Points record `index.space`, a hash of the index's attachment-level dense vectors and the models embedding them. When it changed, old and new points would not be comparable, so sync refuses the index's attachments without `--update`.
- `PAYLOAD_VERSION` is bumped so every point gets `index.space`; the next sync rewrites them from the caches.

## Impact

- `src/semantic/{sync,enrich,index,qdrant,payload}.rs`, `src/delivery/{cli,output}.rs`, docs.
- Specs: `semantic-index-sync`, `semantic-point-payload`.
