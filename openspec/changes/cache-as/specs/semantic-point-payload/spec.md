## MODIFIED Requirements

### Requirement: Enrichment SHALL be optional and cached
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

#### Scenario: Output under the old key
- **WHEN** an output exists only under the key that included the base URL
- **THEN** sync uses it and moves it to the new key
