## Context

- **Today:** one `[embedding]` endpoint, `embed_parts` to choose context lines, one `dense` vector, BM25 through a Qdrant full-text index on `chunk.text` (Qdrant 1.20), and one collection per configuration file.
- **Measurements:** the eval harness (48 queries on 7 papers) is the only measurement so far. The recorded results are in the archived `science-aware-chunking` and `hybrid-search` designs.
- **Qdrant constraint:** Qdrant 1.20.3 rejects adding a named vector, dense or sparse, to an existing collection.
- **Research input:** dense and sparse on the same chunk point fused server-side is the baseline. Contextual headers help cheaply. Title, abstract, tags and body should not share one vector: keep a document level with its own vector next to the chunk level. Separate vectors pay off only when an ablation shows it.

## Configuration shape

```toml
[embeddings.qwen3]
api = "openai"                         # adapter; later changes add jina, voyage, cohere
base_url = "http://localhost:11434/v1"
model = "qwen3-embedding:0.6b"
# dimensions = 1024
batch_size = 32
concurrency = 4
query_prefix = "Instruct: Given a question about a scientific text, retrieve passages that answer it\nQuery: "
document_prefix = ""
# api_key_env = "PROVIDER_API_KEY"

[vectors.body]                         # chunk text with context lines
type = "dense"
embedding = "qwen3"
level = "chunk"
context = ["title", "headings", "enrichment"]
# blocks = [...]                       # default: every block type the chunker keeps

[vectors.keywords]                     # BM25 over the same chunks
type = "bm25"
level = "chunk"
language = "english"                   # Snowball language or "none"
# stopwords = [...]                    # default: LaTeX markup commands
# context = ["title", "headings"]      # also searchable by BM25 when listed

[vectors.paper]                        # one point per item
type = "dense"
embedding = "qwen3"
level = "document"
fields = ["title", "abstractNote", "tags"]

[indexes.main]
collection = "laboro_main"
vectors = ["body", "keywords", "paper"]

[indexes.small-chunks]
collection = "laboro_small"
vectors = ["body", "keywords"]
chunking = { target_chars = 1000, max_chars = 2000 }   # overrides [chunking]
```

## Decisions

### D1. Vectors are compositions over chunk units

The chunker already builds chunks from units that come from MinerU blocks (text, list, equation, table, figure, code, algorithm, ref_text, …). Chunks will keep their units' block types and text internally, so a vector's `blocks` selects which units' content it embeds. The chunk boundaries stay the same for every vector of an index. `context` lines come first, then a blank line, then the selected content, as today. A chunk whose selection is empty gets no value for that vector: Qdrant points may lack some named vectors.

Chunking is per index (top-level `[chunking]` plus per-index overrides), because boundaries are part of what is being compared.

### D2. One collection per index, many named vectors per collection

This follows from the Qdrant constraint. An index's vectors are fixed when its collection is created. Adding a vector means a new index, or `index rebuild --index NAME` after editing it. The embedding cache (D5) makes both cheap.

### D3. Levels: chunk and document

Document points carry `zotero.parent_item`, `index` and `links` (from `zotero-desktop-links`) but no attachment or chunk root.
- **Which items:** they exist for every regular item in the sync scope with a title, PDF or not, so title-and-abstract search covers the whole library.
- **Identity and updates:** their ID is derived from the library and the item key. Their fingerprint is the vector definitions plus the parent hash, so a metadata edit re-embeds only the document vector.
- **Deletion:** unscoped `sync --all` deletes document points of items that left the library, under the same guards as chunk points.

Equation, figure and page points come later (`multimodal-vectors`).

### D4. BM25 as a server-side sparse vector

Qdrant's server-side BM25 inference turns text into a sparse vector with an IDF modifier. That makes BM25 a vector like the others:
- its text is composed per vector (body, with or without headings);
- it works at either level;
- it replaces the `chunk.text` full-text index and its special case in sync.

The stemmer language and stopwords move into the vector. Verify the BM25 inference options (language, stopwords, avg length) on 1.20.3 before relying on them.

### D5. Embedding cache

Layout: `<cache_dir>/embeddings/<vector-id>/<content-id>`.
- **`vector-id`:** a hash of the vector definition and its endpoint identity: adapter, base URL, model, dimensions, document prefix, composition.
- **`content-id`:** for chunk vectors, the MinerU cache key, the effective chunking, the chunker version and the enrichment settings. For document vectors, the parent hash.
- **Contents:** each file holds the vectors of one attachment (or item) in chunk order.

Behaviour:
- Sync looks a vector up before calling the endpoint and writes it after.
- BM25 vectors are computed by Qdrant and not cached.
- The cache is an optimisation only: deleting it changes nothing but cost.

### D6. Fingerprints per index

Each index's fingerprint covers what it writes:
- the attachment identity and MinerU settings;
- the effective chunking and chunker version;
- the enrichment settings;
- the payload version;
- the definitions of its vectors with their endpoints, excluding scheduling-only keys (`batch_size`, `concurrency`).

Changing one vector re-embeds that index only, and the cache answers every unchanged vector.

### D7. Sync fan-out

Per attachment, sync extracts once, then chunks once per distinct effective chunking and enriches once per distinct chunking. It then embeds each needed vector, from the cache or the endpoint, and writes one point set per index. Writes per index keep the existing all-or-nothing guarantee per attachment. `--index NAME` (repeatable) restricts the fan-out, and `status` reports coverage per index.

## Risks

- **Storage:** every index duplicates payloads. A 1024-dimensional vector is 4 KB per chunk per vector, so 100,000 chunks with three dense vectors is about 1.2 GB in Qdrant, plus the same in the embedding cache.
- **Enrichment cost:** enrichment runs per distinct chunking, so a second chunking doubles LLM cost. The design keeps enrichment keyed by chunk text, so identical chunks are not re-enriched.
- **Point-ID formula:** it gains the level. Existing collections are rebuilt anyway because the configuration grammar changes.
