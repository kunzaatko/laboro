## MODIFIED Requirements

### Requirement: Embedded text SHALL carry context
For each vector, the embedded text SHALL be the vector's `context` lines in fixed order (title, abstract, headings, enrichment, references), each on its own line when non-empty, then a blank line and the content of the chunk's units whose block type is in the vector's `blocks`. A chunk whose text is empty for every vector of its index SHALL get no point. A dense vector's endpoint `document_prefix` SHALL be prepended. The stored `chunk.text` SHALL be the full chunk text.

#### Scenario: No headings
- **WHEN** a document has no headings and no enrichment, and the vector's context is `["title", "headings"]`
- **THEN** the embedded text is the title, a blank line, and the chunk text

#### Scenario: Body only
- **WHEN** a vector has `context = []` and default `blocks`
- **THEN** the embedded text is the chunk text alone

#### Scenario: Selected blocks
- **WHEN** a chunk holds a paragraph and a table, and the vector's `blocks = ["table"]`
- **THEN** the embedded text contains the table and not the paragraph

#### Scenario: Empty selection
- **WHEN** a chunk holds no unit of the vector's `blocks`
- **THEN** the point has no value for that vector

#### Scenario: Default parts
- **WHEN** a vector has `context = ["title", "headings", "enrichment"]` and a chunk has heading path `["2 Methods", "2.1 Data"]` and no enrichment
- **THEN** the embedded text is the title, `2 Methods > 2.1 Data`, a blank line, and the chunk text

#### Scenario: References embedded
- **WHEN** a vector's `context` contains `references` and the chunk refers to equation 3
- **THEN** the embedded text contains a line `Equation (3): ` followed by its LaTeX before the blank line

### Requirement: Point IDs SHALL be deterministic UUIDv5
Each point ID SHALL be UUIDv5 in a fixed application namespace. A chunk point's name SHALL be `"{library_type}:{library_id}:chunk:{attachment_key}:{fingerprint}:{ordinal}"`; a document point's name SHALL be `"{library_type}:{library_id}:document:{item_key}:{fingerprint}"`.

#### Scenario: Rerun
- **WHEN** the same attachment with the same fingerprint is indexed twice
- **THEN** the same point IDs are written

## REMOVED Requirements

### Requirement: Chunk text SHALL have a BM25 full-text index
**Reason**: BM25 becomes a configurable sparse vector (`type = "bm25"`), so its text composition and level are chosen like other vectors.
**Migration**: Declare a `bm25` vector with the former `[search].keyword_language` and `keyword_stopwords` as `language` and `stopwords`, and rebuild the index.

## ADDED Requirements

### Requirement: Points SHALL record their level
Every point SHALL hold `index.level`, `chunk` or `document`, and `index.level` SHALL be a declared keyword payload index.

#### Scenario: Filtering by level
- **WHEN** a query is restricted to `index.level = "document"`
- **THEN** only document points are returned

### Requirement: Document points SHALL describe one item
An index with a document-level vector SHALL hold one document point per regular parent item in the sync scope that has a title, whether or not it has a PDF. Its payload SHALL have the roots `zotero.parent_item`, `index` and `links` (only `links.item`), and its embedded text SHALL be the vector's `fields` (default `title` and `abstractNote`), one `field: value` line each, leaving out fields without a value.

#### Scenario: Item without a PDF
- **WHEN** an item with a title and an abstract has no attachment
- **THEN** the index holds its document point and no chunk point

#### Scenario: Tags and creators
- **WHEN** a document vector's `fields = ["title", "tags", "creators"]`
- **THEN** the embedded text has the title, the tags comma-separated and the creator names
