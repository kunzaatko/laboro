## Context

Enrichment answers are cached by their exact prompt. Three things tie prompts to chunk sizes today: element placement by chunk mentions, element windows cut from chunk texts, and one context note per chunk. Measured on the two fixture papers when raising `target_chars` from 1,600 to 2,400/3,200: element reuse 16/30 and 10/30 on the paper with figures (39/39 on the one without), context-note reuse 20/39 and 9/34.

## Goals / Non-Goals

**Goals:** chunk sizes affect only chunks and embeddings; one migration so an existing cache survives the switch.

**Non-goals:** making notes independent of the enrichment model or window (those are real inputs); migrating across different chunking or enrichment settings.

## Decisions

### D1. Placement after the mentioning paragraph

Mentions are counted per paragraph (a paragraph naming Figure 3 twice counts once), in body text only: not in captions, tables or the bibliography. An element mentioned in exactly one paragraph moves to right after it. The pair is unbreakable when paragraph plus element fit `max_chars`; otherwise the element starts the next chunk. A split table attaches only its first piece. Equations never move. Elements mentioned in several or no paragraphs stay put.

Alternative: move multiply-mentioned elements after their first mention. Rejected for now: the current behaviour for them is unchanged and they are rarer.

### D2. Windows from blocks

Element and context windows are cut from the section's paragraphs, tables and lines in document order after placement, never from chunk pieces, so `max_chars` splits do not reach them. The existing cut rules (between paragraphs, then rows or sentences) stay.

### D3. Context regions

A section is split at paragraph boundaries into the fewest near-equal parts of at most `region_chars`; a single paragraph longer than that is one region. Each region gets one note, prompted with the region as the passage and the section window around it. A chunk takes the note of the region holding most of its characters (ties: the earlier region). A region no chunk takes still gets its note, recorded on the first chunk overlapping it, so the requests never depend on chunk sizes.

Why 3,200 characters (about 800 tokens): no study compares note granularities; every published setup writes one note per chunk, with chunks of 800 tokens (Anthropic's contextual retrieval), about 1,500 characters (Mangla 2026) or about 250 tokens (QASPER ablations). Gains of LLM notes over heading-path prefixes are small and mixed in independent studies (+5.5 recall points under hybrid retrieval in one, below a placebo prefix on one corpus in another), largest for lexical retrieval. A region much smaller than the chunk wastes notes a chunk never uses; a much larger one dilutes the note into a section summary, which heading paths already give. 3,200 equals the default `max_chars` and Anthropic's chunk size, so a default chunk gets about one note; it halves the requests at `target_chars = 1600`. The eval set should compare 1,600, 3,200 and whole sections before the default is trusted.

### D4. `laboro index migrate`

Takes the sync selectors, `--dry-run` and the index lock. For each selected attachment with a cached MinerU result it chunks the paper the old way and the new way with the current configuration, and copies each cached answer to its new key:

- element descriptions: same element (its block and content, which both chunkings share), exact copy;
- context notes: a region gets the old note of the old chunk holding the region's middle character, written with `migrated: true`.

No model, embedding or Qdrant request. It reports copied, already present and missing (no old entry: enriched under other settings, or never). Old entries are left in place. Run it before changing any chunking or enrichment setting. The old placement and prompt builders live in one module that this command alone uses, deleted with it in the next minor release.

### D5. Legacy key adoption removed

The fallbacks that read enrichment entries keyed with the base URL and embedding entries keyed with `api` and `base_url` (added in 0.16) go. Caches used once since then were already moved.

## Risks / Trade-offs

- A region note situates a region, not one passage; retrieval may lose a little. → Measure with the eval set; `region_chars` can match the chunk size.
- Migrated notes describe a neighbouring passage. → Marked `migrated`, so a later re-enrichment can select them.
- Every index is re-embedded once (new chunker version). → Embedding is the cheap part; announced in the changelog.
