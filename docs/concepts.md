---
icon: lucide/network
---

# How indexing and search fit together

The configuration names five kinds of objects. Each one builds on the one
before it:

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 400}}}%%
flowchart TB
    emb("<code>[embeddings.*]</code><br/><i>endpoints</i>") --> vec("<code>[vectors.*]</code><br/><i>what is embedded</i>")
    vec --> idx("<code>[indexes.*]</code><br/><i>one Qdrant collection</i>")
    idx --> ret("<code>[retrieval.*]</code><br/><i>profiles</i>")
    ret --> use("<code>zotero_semantic_search</code><br/><code>laboro index search</code>")
    rr("<code>[rerankers.*]</code>") -.-> ret
    mod("<code>[models.*]</code> + <code>[enrichment.*]</code>") -.-> vec
    click emb href "../configuration/#embeddingsname"
    click vec href "../configuration/#vectorsname"
    click idx href "../configuration/#indexesname"
    click ret href "../search/#retrieval-profiles"
    click use href "../search/#zotero_semantic_search"
    click rr href "../search/#rerank"
    click mod href "../chunking/#enrichment"
    classDef default rx:14,ry:14
```

- An **embedding endpoint** turns text (or images) into vectors.
- A **vector** says what is embedded, at which level and with which endpoint.
  BM25 vectors need no endpoint: Qdrant computes them.
- An **index** is one Qdrant collection, holding the vectors it lists.
- A **retrieval profile** searches one index: which vectors, how their results
  are fused, and whether they are reranked.
- **Chat models** are optional. They write the context notes and element
  descriptions that vectors can embed. **Rerankers** are optional too; they
  reorder a profile's hits.

## A paper becomes points

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 400}}}%%
flowchart TB
    pdf("<b>PDF</b>") --> blocks("<b>MinerU blocks</b><br/><i>text, equations, figures, tables</i>")
    blocks --> chunks("<b>chunks</b><br/><i>by section</i>")
    blocks --> elems("<b>elements</b><br/><i>equation, figure, table</i>")
    item("<b>Zotero item</b>") --> doc("<b>document point</b><br/>vector <code>paper</code>")
    chunks --> cp("<b>chunk points</b><br/>vectors <code>body</code>, <code>keywords</code>")
    elems --> ep("<b>element points</b><br/><i>linked to their chunk</i>")
    click blocks href "../chunking/#how-documents-are-chunked"
    click chunks href "../chunking/#sizes"
    click elems href "../chunking/#equations-figures-and-tables"
    click doc href "../chunking/#what-is-embedded"
    click cp href "../chunking/#what-is-embedded"
    click ep href "../search/#equations-figures-and-tables"
    classDef default rx:14,ry:14
```

- **Chunk points:** chunks of about `target_chars`, cut along sections. A chunk
  vector embeds the chunk text with its `context` lines: title, headings, the
  context note and the descriptions of its elements. See
  [Chunking](chunking.md).
- **Element points:** optional, one per equation run, figure or table. Each one
  carries the ID of the chunk that holds it, so a search that matches it
  returns that chunk.
- **Document points:** one per Zotero item, from its `fields` (title, abstract,
  tags…). A profile on a document vector returns papers, not passages.

Each point holds only the vectors of its level. All of them carry the Zotero
metadata that [search filters](search.md#filters) and citations use.

## A query

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 400}}}%%
flowchart TB
    subgraph find [" "]
        direction LR
        q("<b>query</b>") -.-> docs("<b>documents</b><br/><i>optional</i>") -.-> pf("<b>prefetch</b><br/><i>one search<br/>per vector</i>")
        q --> pf
    end
    subgraph rank [" "]
        direction RL
        fuse("<b>fusion</b><br/><code>rrf</code> or <code>dbsf</code>") --> rr("<b>rerank</b><br/><i>optional</i>") --> th("<code>min_relevance</code><br/><i>optional</i>") --> hits("<b>hits</b>")
    end
    find --> rank
    click docs href "../search/#two-step-search"
    click pf href "../search/#retrieval-profiles"
    click fuse href "../search/#fusion"
    click rr href "../search/#rerank"
    click th href "../search/#relevance-threshold"
    click hits href "../search/#hits"
    classDef default rx:14,ry:14
    style find fill:none,stroke:none
    style rank fill:none,stroke:none
```

1. **Prefetch:** each listed vector returns up to `candidates` points. A dense
   vector embeds the query first; BM25 does not.
2. **Documents:** with `documents`, the chunk search is limited to the best
   papers first ([two-step search](search.md#two-step-search)).
3. **Fusion** merges the lists by rank (`rrf`) or by normalised score (`dbsf`).
4. **Rerank** has a cross-encoder reread the fused candidates.
5. **`min_relevance`** drops reranked hits below the threshold, so weak
   matches return nothing rather than noise.

## The setup `laboro config init` writes

| Table | What it sets up |
|---|---|
| `[embeddings.qwen3]` | Local Ollama with `qwen3-embedding:0.6b`, 1024 dimensions. A commented `[embeddings.cohere]` shows a hosted text and image endpoint. |
| `[vectors.body]` | Dense chunk vector, with `context = ["title", "headings", "enrichment", "element_descriptions"]`. |
| `[vectors.keywords]` | BM25 chunk vector, English stemming, LaTeX commands as stopwords. |
| `[vectors.paper]` | Dense document vector from title, abstract and tags. |
| `[vectors]` | Commented element vectors: `equations`, `equation_keywords`, `figures`, `tables`, `figure_images`. |
| `[indexes.main]` | The `laboro_main` collection with `body`, `keywords` and `paper`. |
| `[models.*]`, `[enrichment.*]` | Commented. Without them, nothing is enriched and the `enrichment` and `element_descriptions` lines stay empty. |
| `[retrieval.hybrid]` | The default: `body` + `keywords`, 50 candidates each, fused with RRF. |
| `[retrieval.papers]` | `paper` only: one hit per paper. |
| `[retrieval.notation]` | `keywords` only: exact symbols and acronyms, with no embedding request. |
| `[rerankers.*]` | Commented: a local BGE reranker and Cohere through OpenRouter. |

This works with Ollama and Qdrant alone. Two additions helped most on the
evaluation set: enrichment, so chunks embed their element descriptions, and a
reranker on `hybrid`. See [Recommended setup](search.md#recommended-setup).
Element vectors and image vectors are optional; [Search](search.md#equations-figures-and-tables)
explains when they help. To compare setups on your own library, define them as
profiles and run [`index eval`](indexing.md#index-eval).

Every key is listed in [Configuration](configuration.md#embedding-endpoints-vectors-and-indexes).
