## Why

Changing the chunk size today re-requests enrichment that has nothing to do with chunk size. On the PLOS fixture, going from `target_chars = 1600` to `2400` keeps only 16 of 30 element descriptions and 20 of 39 context notes cached:

- figures and tables follow the *chunk* that mentions them once, so bigger chunks move them, which changes the section text around every element;
- element windows are cut from chunk texts, whose pieces depend on `max_chars`;
- a context note is written for one chunk, so every moved boundary asks for a new note.

The chunk size should be a cheap experiment: re-chunk and re-embed, nothing else.

## What Changes

- A figure or table mentioned in exactly one paragraph moves to right after that paragraph and is kept in the paragraph's chunk when the pair fits `max_chars`. Elements mentioned in several or no paragraphs stay where MinerU put them. Mentions are counted per paragraph over the whole paper, so placement no longer depends on chunk sizes.
- Element prompts take their window from the section's blocks in document order, not from chunk texts.
- Context notes are written per **region**: each section is split at paragraph boundaries into near-equal parts of at most `region_chars` (new key on `[enrichment.context]`, default 3,200). A chunk takes the note of the region that holds most of its text.
- A one-time `laboro index migrate` carries cached enrichment over to the new inputs without model calls: element descriptions exactly, context notes approximately (each region gets the old note of the chunk at its middle, marked as migrated). It is removed in the next minor release.
- The adoption of cache entries under the pre-0.16 keys (enrichment with base URL, embeddings with `api` and `base_url`) is removed. **BREAKING** for caches not touched since 0.16: those entries are requested again.
- The chunker and context prompt versions change, so every attachment is re-chunked and re-embedded once.

## Capabilities

### Modified Capabilities

- `semantic-point-payload`: placement after the mentioning paragraph; the enrichment cache without the old-key scenario.
- `semantic-index-sync`: context regions, chunk-size-independent inputs, the migration command; the embedding cache without the old-key scenario.
- `semantic-index-configuration`: `region_chars`.

## Impact

- `src/semantic/mineru/chunker.rs` (placement, unbreakable pairs), `src/semantic/enrich.rs` (regions, windows from blocks, legacy keys gone), `src/semantic/embedding_cache.rs` and `sync.rs` (legacy adoption gone), a temporary `src/semantic/enrich/migrate.rs` holding the old placement and prompts, the CLI.
- One full re-embed per index after upgrading; enrichment is free for papers migrated first.
