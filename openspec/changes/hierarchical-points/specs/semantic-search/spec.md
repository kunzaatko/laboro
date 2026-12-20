## ADDED Requirements

### Requirement: Element prefetches SHALL return grouped chunks
A profile that prefetches an equation, figure or table vector SHALL fuse its prefetches once, group the fused points by `index.chunk_id` in fused order, up to three points per chunk, and return one chunk hit per group, scored by its best point. Chunks missing from their group SHALL be fetched by ID in one request. `group_by_item` SHALL apply after this grouping. Such a profile SHALL return no element hits.

#### Scenario: Equation leads to its passage
- **WHEN** an equation point ranks first and the chunk that holds it is not among the fused points
- **THEN** the first hit is that chunk, fetched by ID, with the equation in its `matched`

#### Scenario: Chunk and element agree
- **WHEN** a chunk point and a figure point of the same chunk are both fused
- **THEN** one hit is returned for that chunk, with the figure in its `matched`

### Requirement: Chunk hits SHALL list their matched elements
A chunk hit of a profile with element prefetches SHALL include `matched`: the elements of its group in fused order, each with `kind`, `labels` (omitted when empty), `content`, `description` (when enriched), `page` and, for a figure or table with an image, its image resource URI. Hits without matched elements SHALL omit `matched`.

#### Scenario: Figure match
- **WHEN** figure 5 of attachment `ATT12345` matches a query
- **THEN** the hit of its chunk lists it in `matched` with its caption and `laboro://attachments/ATT12345/images/…`
