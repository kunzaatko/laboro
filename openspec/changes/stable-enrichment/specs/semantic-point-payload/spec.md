## REMOVED Requirements

### Requirement: Figures and tables SHALL belong to the chunk that mentions them
**Reason**: Counting mentions per chunk made placement, and every prompt around it, depend on chunk sizes.
**Migration**: None; placement now follows the mentioning paragraph (see the added requirement). `laboro index migrate` carries cached descriptions over.

### Requirement: Enrichment SHALL be optional and cached
**Reason**: The adoption of entries under the pre-0.16 key (with the base URL) is removed.
**Migration**: None; such entries are requested again.

## ADDED Requirements

### Requirement: Figures and tables SHALL follow the paragraph that mentions them
A figure or table mentioned in exactly one paragraph of body text (not a caption, table or bibliography; a paragraph counts once) SHALL be placed right after that paragraph, and kept in its chunk when both fit `max_chars`; otherwise it SHALL start the next chunk. A split table SHALL attach its first piece. Equations, and elements mentioned in no or several paragraphs, SHALL stay where they stand.

#### Scenario: Table placed on another page
- **WHEN** Table 1 floats to page 5 under "3.3.3" and only one paragraph of "4.2" mentions it ("Tables 1 and 2 report the results")
- **THEN** Table 1 follows that paragraph in the same chunk, with the heading path of "4.2"

#### Scenario: Mentioned in two paragraphs
- **WHEN** Figure 5 is mentioned in paragraphs of sections 4.2 and 4.4
- **THEN** it stays where MinerU placed it

#### Scenario: Mention in another caption
- **WHEN** Table 2's caption says "Same notation as Table 1"
- **THEN** that mention does not count for Table 1

#### Scenario: Pair too large
- **WHEN** a 1,500-character paragraph is the only one mentioning a 2,500-character table and `max_chars` is 3,200
- **THEN** the table starts the chunk after the paragraph's

#### Scenario: Chunk size change
- **WHEN** `target_chars` changes from 1,600 to 2,400
- **THEN** every figure and table stands after the same paragraph as before

### Requirement: Enrichment SHALL be optional and cached by model and input
When `[enrichment]` is configured, sync SHALL generate text for each configured target (`context`, `equations`, `tables`, `figures`) through the chat endpoint, store the joined result in `chunk.enrichment`, and cache every output on disk. Without `[enrichment]` no requests SHALL be made and `chunk.enrichment` SHALL be omitted.

#### Scenario: Cache key
- **WHEN** an output is generated
- **THEN** it is stored at `<cache_dir>/enrichment/<sha256>.json`, keyed by the model's `cache_as` name (else its ID), reasoning effort, prompt version, target, input text and context window

#### Scenario: Re-sync after a fingerprint change
- **WHEN** an attachment is re-indexed with unchanged chunks and enrichment settings
- **THEN** every enrichment output is read from the cache and no chat request is sent

#### Scenario: Chat endpoint fails
- **WHEN** a chat request fails or times out
- **THEN** the attachment fails, its existing points are unchanged and other attachments continue

#### Scenario: Another name of the same model
- **WHEN** `[models.fast].model` changes from `{ id = "m", cache_as = "m" }` to `{ id = "m:flex", cache_as = "m" }`, or the model's `base_url` changes
- **THEN** no cached output is requested again and no attachment is re-indexed
