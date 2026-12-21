## REMOVED Requirements

### Requirement: Embeddings SHALL be cached by vector and content
**Reason**: The adoption of entries under the pre-0.16 key (with `api` and `base_url`) is removed.
**Migration**: None; such entries are embedded again.

## ADDED Requirements

### Requirement: Embeddings SHALL be cached by model and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (the model's `cache_as` name, else its ID, and `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --all --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`

### Requirement: Context notes SHALL be written per region
Each section SHALL be split at paragraph boundaries into the fewest near-equal regions of at most `region_chars` (a longer paragraph is one region). The `context` model SHALL write one note per region, prompted with the region and the section window around it. A chunk SHALL take the note of the region holding most of its characters, the earlier one on a tie; a region no chunk takes SHALL still be requested.

#### Scenario: Two chunks in one region
- **WHEN** a 3,000-character section forms two chunks and `region_chars` is 3,200
- **THEN** one context request is sent and both chunks carry its note

#### Scenario: Long section
- **WHEN** a section has 7,000 characters in paragraphs of about 700
- **THEN** it forms three regions of about 2,300 characters

### Requirement: Enrichment inputs SHALL not depend on chunk sizes
Element and context prompts SHALL be built from the section's blocks in document order after placement, never from chunk texts or pieces, so that `target_chars`, `max_chars` and `min_chars` change no prompt.

#### Scenario: Larger chunks
- **WHEN** `[chunking]` changes `target_chars` from 1,600 to 2,400 and `max_chars` from 3,200 to 4,800, and the index is synced again
- **THEN** no enrichment request is sent and every chunk is embedded again

### Requirement: A one-time command SHALL carry cached enrichment to the new inputs
`laboro index migrate` SHALL take the sync selectors, `--dry-run` and the index lock, chunk each selected attachment with a cached MinerU result the former and the current way under the current configuration, and copy each cached answer to its current key: element descriptions by element, a region's note from the former chunk holding the region's middle, marked `migrated`. It SHALL send no model, embedding or Qdrant request and report copied, present and missing answers.

#### Scenario: Migrating before a chunk size change
- **WHEN** a library enriched by 0.20 is migrated, then synced with the same settings
- **THEN** no enrichment request is sent

#### Scenario: Settings changed before migrating
- **WHEN** `[enrichment.figures]` names another model than the cache was written with
- **THEN** the figure descriptions are reported missing and the next sync requests them

## MODIFIED Requirements

### Requirement: Enrichment SHALL describe each element once per target
Sync SHALL send each context region outside bibliography and front matter to the `context` model, and each equation run, figure and table outside bibliography chunks to its kind's model, with a versioned prompt per kind whose context marks the element (`[Equation (4)]`) and gives it once; a `vision = true` model SHALL get a figure's image crop as a data URL. Answers SHALL be cached by target, model, prompt version, window and input (with image bytes), which the fingerprint covers.

#### Scenario: Model change of one target
- **WHEN** `[enrichment.figures]` moves to another model
- **THEN** only figure descriptions are requested again; context, equation and table descriptions come from the cache

#### Scenario: Figure image
- **WHEN** a figure with an image is enriched by a vision model
- **THEN** the request carries the image as a `data:image/...;base64,` URL

#### Scenario: One description, two uses
- **WHEN** an equation of chunk 4 is described
- **THEN** the equation point embeds it as its `description` part and chunk 4's vectors with `element_descriptions` embed it as a context line

#### Scenario: Element in its context
- **WHEN** Equation (4) is described
- **THEN** the prompt's context shows `[Equation (4)]` where the equation stands and its LaTeX appears only in the `<latex>` block
