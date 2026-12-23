---
icon: lucide/network
---

# How indexing and search fit together

The configuration names five kinds of objects. Each one builds on the one
before it:

```mermaid
flowchart TB
    emb["[embeddings.*]<br/>endpoints"] --> vec["[vectors.*]<br/>what is embedded"]
    vec --> idx["[indexes.*]<br/>one Qdrant collection"]
    idx --> ret["[retrieval.*]<br/>profiles"]
    ret --> use["zotero_semantic_search<br/>laboro index search"]
    rr["[rerankers.*]"] -.-> ret
    mod["[models.*] + [enrichment.*]"] -.-> vec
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
flowchart TB
    pdf["PDF"] --> blocks["MinerU blocks<br/>text, equations, figures, tables"]
    blocks --> chunks["chunks<br/>by section"]
    blocks --> elems["elements<br/>equation, figure, table"]
    item["Zotero item"] --> doc["document point<br/>vector: paper"]
    chunks --> cp["chunk points<br/>vectors: body, keywords"]
    elems --> ep["element points<br/>linked to their chunk"]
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
flowchart TB
    q["query"] --> pf["prefetch<br/>one search per vector"]
    q -.-> docs["documents (optional)<br/>best papers first"]
    docs -.-> pf
    pf --> fuse["fusion<br/>rrf or dbsf"]
    fuse --> rr["rerank (optional)"]
    rr --> th["min_relevance<br/>(optional)"]
    th --> hits["hits<br/>passages or papers"]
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
