---
icon: lucide/search
---

# Search

The MCP tool `zotero_semantic_search` and the command `laboro index search`
search the points that [`index sync`](indexing.md) wrote to Qdrant: passages
(chunks of PDFs) and, with a document-level vector, papers (one point per
item). It answers from the Qdrant payload
alone, without a Zotero request, and every hit carries what is needed to cite
it.

It is a separate tool from `zotero_search_items`, Zotero's own metadata search:
use semantic search for what a paper *says*, and the native search for titles,
authors and exact fields.

## Retrieval profiles

A retrieval profile is a named way to search one index. The configuration
defines them under `[retrieval.NAME]` and names the default with
`[retrieval].default`; a client picks one per call with the tool's `profile`
argument, whose allowed values are the configured names. The server
instructions list each profile with its description, and the MCP resource
`laboro://docs/semantic/retrieval-profiles` describes each in full: its index,
vectors, fusion, rerank, what a hit is, and its cost.

`laboro config init` ships three:

| Profile | Searches | Returns | Best for |
|---|---|---|---|
| `hybrid` (default) | the `body` dense vector and the `keywords` BM25 vector of chunks, fused | passages | questions about what papers say |
| `papers` | the `paper` dense vector of items (title, abstract, tags) | papers | which papers are about a topic |
| `notation` | the `keywords` BM25 vector only; no embedding request | passages | symbols, acronyms, identifiers, equation names |

A profile has these keys:

| Key | Meaning |
|---|---|
| `description` | Required. Tells a model when to pick the profile; it goes into the server instructions. |
| `index` | Required. The `[indexes.NAME]` to search. |
| `prefetch` | Required. One or more `{ vector = "NAME", candidates = 50 }`: each vector of the index is searched for up to `candidates` points (1–1000, at least the requested limit). A vector's level decides which points are searched: chunk, equation, figure, table or document. With an equation, figure or table vector, the profile returns [chunks grouped with their elements](#equations-figures-and-tables). |
| `fusion` | `rrf` or `dbsf`; required with several prefetches, not allowed with one. |
| `rrf_k` | The RRF constant; Qdrant's default when unset. |
| `rrf_weights` | With `fusion = "rrf"`: one positive weight per prefetch, in prefetch order; equal weights when unset. |
| `documents` | `{ vector = "NAME", candidates = 10 }`: a [two-step search](#two-step-search). |
| `rerank` | `{ reranker = "NAME", candidates = 50, text = [...], min_relevance = 0.3 }`: [rerank](#rerank) the fused candidates, dropping those below the [threshold](#relevance-threshold). |

The dense query is embedded with the endpoint's `query_prefix` (for Qwen3
embeddings, an instruction describing the task); a BM25 query is the raw text,
which Qdrant stems with the vector's language.

### Fusion

With several prefetches, Qdrant runs each with the same filter and fuses the
lists:

- `fusion = "rrf"`: reciprocal rank fusion. It uses only the ranks, so cosine
  and BM25 scores need no calibration. `rrf_k` sets its constant, and
  `rrf_weights = [3, 1]` weights the prefetches in order (here a dense prefetch
  three times as much as a keyword one); Qdrant's weighted RRF needs 1.17 or
  newer. Tune the weights with [`index eval`](indexing.md#index-eval).
- `fusion = "dbsf"`: distribution-based score fusion, which normalises the
  scores of each list before adding them.

On the evaluation set, DBSF and `candidates = 100` differed from RRF with 50 by
one query's rank, and `rrf_k = 60` was worse (see
[Benchmarks](benchmarks.md#hybrid-search)).

### Equations, figures and tables

Element vectors (`level = "equation"`, `"figure"` or `"table"`, see
[Chunking](chunking.md#equations-figures-and-tables)) let a question match an
equation by its description, a figure by its caption or a table by its rows.
A profile that prefetches one still returns passages: every element point
carries the ID of the chunk that holds it (`index.chunk_id`). Laboro asks for
every fused point (the sum of the prefetches' `candidates`) and groups them by
that ID in fused order, up to three points per chunk. Each
group becomes the hit of its chunk, scored by its best point, and the elements
among its points are listed in the hit's `matched`; a chunk whose own point was
not among them is fetched by ID. So an equation that matches leads to the
passage that introduces and explains it, and the reranker reads that passage.

```toml
[retrieval.hybrid]
description = "General questions about the content of papers, including equations, figures and tables."
index = "main"
prefetch = [
  { vector = "body", candidates = 50 },
  { vector = "keywords", candidates = 50 },
  { vector = "equations", candidates = 20 },   # a quota per point kind
  { vector = "figures", candidates = 20 },
]
fusion = "rrf"
```

Each prefetch's `candidates` is its quota: a small one keeps element matches
from crowding out passages on questions about prose. Profiles without element
vectors are unchanged and their hits have no `matched`.

A figure can also be found by its image: a `type = "image"` figure vector
(through an embedding endpoint with `image = true`, see
[Configuration](configuration.md#embedding-endpoints-vectors-and-indexes))
embeds the figure's crop, and its prefetch matches the query, embedded as text
by the same model, against it. It groups like any element vector. Prefetch it
instead of the figure's text vector, not next to it: fusion adds the two ranks
of the same figure point, which pushes figures above the passages of every
other question (see [Benchmarks](benchmarks.md#figure-image-vectors)). On the
evaluation set, whose figures have captions and descriptions, it gained
nothing over the text vector.

### Two-step search

`documents = { vector = "paper", candidates = 10 }` first searches the item
points with that document-level vector and then searches the other prefetches
(chunk or element) only within the best `candidates` items. Use it when the question names a topic
whose papers are known by their abstracts: it keeps passages of unrelated
papers out. It costs one more query (and one more embedding request when the
vector's endpoint differs).

### Rerank

`[rerankers.NAME]` is a rerank endpoint, `POST {base_url}/rerank`. `api`
says its shape: `cohere` (the default: `query` and `documents` in,
`results[].relevance_score` out), which Cohere, OpenRouter, Jina, Voyage,
vLLM, Infinity and llama.cpp's `llama-server --reranking` accept, or `tei`
(`query` and `texts` in, a bare list of `{index, score}` out), Hugging Face
Text Embeddings Inference:

```toml
[rerankers.bge]
base_url = "http://127.0.0.1:8080/v1"
model = "bge-reranker-v2-m3"
concurrency = 1            # requests in flight
# api = "tei"              # for Text Embeddings Inference
# price = { searches = 2.0 }   # see Costs in Indexing; a request without reported units is one search

[rerankers.cohere]         # Cohere Rerank through OpenRouter: the query and the candidates' text go to the provider
base_url = "https://openrouter.ai/api/v1"
model = "cohere/rerank-5-fast"
api_key_env = "OPENROUTER_API_KEY"
price = { input = 0.02 }   # OpenRouter also reports what it charged
```

A profile's `rerank = { reranker = "bge", candidates = 50 }` fetches
`candidates` hits, sends their text to the reranker and returns the best by its
relevance score. `text` chooses what the reranker reads, in order, from
`title`, `abstract`, `headings`, `element_descriptions` (the descriptions of
the chunk's equations, figures and tables, when enriched by their targets)
and `text` (default `title`, `headings`, `text`). It always reads
passages or papers: in a profile that searches elements, the chunks they
belong to. A reranker reads every candidate in full, so it adds latency in
proportion to `candidates`: with `bge-reranker-v2-m3` (4-bit) in
`llama-server` on a laptop, 50 candidates took about 8 seconds per query; Cohere
Rerank 5 through OpenRouter took about 0.7–0.8 seconds. On the evaluation set
the local reranker raised recall@1 from 0.69 to 0.81, and Cohere Rerank 5 Pro
from about 0.63 to 0.98, with element descriptions in its text (see
[Benchmarks](benchmarks.md#rerank)), so it pays off where a precise answer is
worth a second and a hosted provider.

### Recommended setup

On the evaluation set, two things helped most:

1. **Element descriptions in the chunk vector.** With `[enrichment.*]` targets
   configured, a chunk vector whose `context` lists `enrichment` and
   `element_descriptions` (as `laboro config init` writes it) embeds each
   chunk with its context note and the descriptions of its equations,
   figures and tables. Without a reranker, this raised recall@1 from 0.67 to
   0.77.
2. **A hosted reranker on the hybrid profile.** Cohere Rerank 5 through
   OpenRouter, reading the element descriptions too, raised recall@1 to 0.94
   (Rerank 5 Fast) or 0.98 (Rerank 5 Pro), for about a second and a tenth of a
   cent per query:

```toml
[rerankers.cohere]
base_url = "https://openrouter.ai/api/v1"
model = "cohere/rerank-5-fast"     # or cohere/rerank-5-pro
api_key_env = "OPENROUTER_API_KEY"

[retrieval.hybrid]
# ... prefetch and fusion as shipped
rerank = { reranker = "cohere", candidates = 50, text = ["title", "headings", "element_descriptions", "text"] }
```

Element prefetches and figure image vectors stay optional: without a reranker
they did not beat this setup, and with one they made no difference (see
[Benchmarks](benchmarks.md#rerank)).

### Relevance threshold

A reranked profile returns `limit` hits however weak they are, unless it has a
threshold: hits the reranker scores below `min_relevance` are dropped after
reranking, so a search may return fewer hits, or none when nothing in the
library is relevant. `[rerankers.NAME].min_relevance` is the default for every
profile using that reranker, and a profile's
`rerank = { ..., min_relevance = 0.5 }` overrides it:

```toml
[rerankers.cohere]
base_url = "https://api.cohere.com/v2"
model = "rerank-v3.5"
api_key_env = "COHERE_API_KEY"
min_relevance = 0.3

[retrieval.strict]
# ...
rerank = { reranker = "cohere", candidates = 50, min_relevance = 0.5 }
```

Calibrated rerankers (Cohere, Jina, Voyage) score from 0 to 1; self-hosted ones
(TEI, vLLM, llama.cpp) may return raw logits, so the threshold is only checked
to be a number, and a good value depends on the model: measure it with
`answer = false` queries in [`index eval`](indexing.md#index-eval). A threshold
without `rerank` is a configuration error. When the threshold drops every hit,
the search still succeeds: the result has no hits and its summary says that no
passage reached the threshold with that profile, which tells a model that the
library has nothing relevant rather than that the search failed. Thresholds
change nothing that is indexed.

### Keyword search

A `bm25` vector is a sparse vector that Qdrant computes from the vector's text
with its `qdrant/bm25` model: the text is tokenized, stopwords removed, words
stemmed, and the collection's IDF weights applied at query time. Laboro sends
only text; no embedding endpoint is involved.

`language` (default `english`) selects the Snowball stemmer and the language's
stopwords; `"none"` disables both. `stopwords` adds words to ignore; the default
is a list of LaTeX markup commands that format but name nothing (`mathbf`,
`mathrm`, `boldsymbol`, `left`, `right`, `begin`, `end`, `quad`, `tag`, …).
Math operators such as `frac`, `sum`, `partial` and `sqrt` are kept. The text of
a BM25 vector is composed like a dense one's, so a chunk-level BM25 vector with
`context = ["title"]` also matches title words.

!!! warning "Qdrant 1.15.2 or newer"

    BM25 vectors use Qdrant's server-side inference, available since 1.15.2;
    Laboro is tested against 1.20.3.

## `zotero_semantic_search`

### Arguments

| Argument | Type | Meaning |
|---|---|---|
| `query` | string, required | What to find. A sentence or question works best for dense profiles; for keyword-only profiles use the exact terms or symbols. |
| `limit` | 1-50, default 10 | Number of hits returned. |
| `profile` | one of the configured profile names | Defaults to `[retrieval].default`. |
| `filter` | a filter object | Restricts the search; see [Filters](#filters). |
| `include_bibliography` | boolean, default false | Also return reference lists, which are excluded otherwise because they rarely answer a question. |
| `detail` | `concise` (default) or `full` | `full` adds each hit's `references` and page URIs. |

### Filters

`filter` has Qdrant's filter structure over Laboro's field names: `must` (all
conditions hold), `should` (at least one holds), `must_not` (none holds),
`min_should` (`{"conditions": [...], "min_count": N}`) and nested filters. A
condition is `{"key": FIELD, "match": ...}` with `value`, `any`, `except` or
`text`, `{"key": FIELD, "range": ...}` with `gt`, `gte`, `lt`, `lte`, or
`{"is_empty": {"key": FIELD}}`.

| Field | Type | On | Conditions |
|---|---|---|---|
| `item_key`, `item_type` | keyword | all points | `match.value`, `match.any`, `match.except`, `is_empty` |
| `attachment_key` | keyword | passages | as above |
| `tags`, `collections` | keyword list | all points | as above; matches when any element does |
| `year` | integer | all points | `range`, `match.value`, `match.any`, `match.except`, `is_empty` |
| `page` | integer | passages | as above |
| `date_added` | datetime | all points | `range` with RFC 3339 date-times or dates (`2026-12-01`, midnight UTC), `is_empty` |
| `creators`, `title`, `publication` | full text | all points | `match.text` (every word, any case), `is_empty` |
| `section` | full text | passages | as above; the headings above the passage |

`publication` is the journal, proceedings or book title, or a preprint's
repository (`arXiv`); `section` searches the
headings of passages and of their equations, figures and tables. For example,
passages of items tagged `ml` but not `survey`, published since 2020, from a
Results section:

```json
{
  "must": [
    {"key": "tags", "match": {"value": "ml"}},
    {"key": "year", "range": {"gte": 2020}},
    {"key": "section", "match": {"text": "results"}}
  ],
  "must_not": [{"key": "tags", "match": {"value": "survey"}}]
}
```

The filter applies to every prefetch of the profile (and to its documents
stage) as well as the fused result. It is checked before anything is searched:
an unknown field or a condition the field does not accept is an error naming
its position (`filter.must[1]: "year" is an integer field; use range, ...`),
and filters nest at most three levels deep with at most 32 conditions. Keep in
mind:

- a collection does not include its subcollections: list the child keys with
  `match.any`;
- filters see the library as of the last `laboro index sync`;
- `section` and `page` exist only on passages, so on a profile of paper points
  they match nothing;
- tags are case-sensitive.

`laboro://docs/semantic/filtering` gives the model the same description, and
`laboro://search/facets/{field}` lists the values of a keyword or integer field
in the index with their counts (papers when the index has document points,
passages otherwise), for example the tags to filter on. It lists at most 1,000
values, most frequent first, and says `truncated: true` when there are more.

### Hits

A response lists the hits, best first, and once per item its metadata in
`items`, by item key: `title`, `creators`, `year`, `item_type`, `DOI` and
`citation_key`, ready to cite. Each hit has:

- `score`: from the profile's last stage: cosine similarity (one dense
  prefetch), BM25 score (one BM25 prefetch), fused score, or the reranker's
  relevance score. Compare scores only within one response;
- `level`: `chunk` (a passage) or `document` (a paper);
- `item_key`: the parent item, its entry in `items`, and the key to fetch it in
  full with `zotero_get_items`;
- `abstract`: the item's abstract, on document hits;
- `attachment_key`, `heading_path` and `pages`: where the passage is;
- `text`: the chunk text (chunk hits);
- `matched`: in a profile that searches equations, figures or tables, those of
  the chunk that matched the query: `kind`, `labels`, `content` (the LaTeX, one
  equation per line, the caption, or the table), `description` (when enriched
  by the target of its kind), `page`, and for figures and tables the `image`
  resource URI;
- `references`: equations, figures and tables elsewhere in the document that the
  text cites ("Eq. (3)", "Figure 2"), with their LaTeX or caption and page
  (over MCP only with `detail: full`);
- `resources`: `laboro://` URIs of the hit's images and pages (over MCP the pages
  only with `detail: full`), readable with `zotero_read_document` (`uri`) or
  `resources/read`;
- `section`: the `laboro://` URI of the section that holds the passage, when
  its extraction is cached (chunk hits);
- `attachments`: the item's PDF attachments with the URI of their outline
  (document hits). Sections and outlines are explained in
  [Reading documents](mcp-clients.md#reading-documents);
- `links`: Zotero desktop links, described below.

### Zotero desktop links

Every indexed passage stores links that open Zotero desktop on your machine
(document hits carry only `links.item`):

| Link | Opens |
|---|---|
| `links.item` | `zotero://select/library/items/{item_key}`: selects the item in the library |
| `links.pdf` | `zotero://open-pdf/library/items/{attachment_key}`: the PDF |
| `links.pages` | `zotero://open-pdf/library/items/{attachment_key}?page=N`: the PDF at each page of the passage |

The server's instructions tell the model to cite a passage with its page link,
so an answer can point you straight to the page. `N` is the physical page of
the PDF, counted from 1, not the printed page number. In a group library the
links use `groups/{library_id}` in place of `library`. They need Zotero desktop
with the library on the machine that opens them; they do nothing elsewhere.

`zotero://` links open Zotero; `laboro://` URIs are read through MCP. Points
indexed before links existed get them on the next `laboro index sync`, without
being embedded again.

The server also documents the profiles, the payload and the filters as MCP
resources (`laboro://docs/semantic/retrieval-profiles`,
`laboro://docs/semantic/point-schema`, `laboro://docs/semantic/filtering`) and
lists filter values (`laboro://search/facets/{field}`); see
[MCP clients](mcp-clients.md#resources).

## `laboro index search`

![laboro index search with a local reranker](assets/demo/search.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers.*

`index search` runs one query from the command line, through the same path as
the MCP tool, and prints a block per hit, then what the search spent, or with `--json`
`{"hits": [...], "items": {...}, "usage": {...}}`, the hits and items as the MCP
tool returns them. When a
[relevance threshold](#relevance-threshold) dropped every hit, it says so (with
`--json`, in a `summary` member):

```bash
laboro index search "How is the illumination phase estimated?"
laboro index search --profile notation "S-system" --limit 5 --json
laboro index search "loss function" --filter '{"must": [{"key": "year", "range": {"gte": 2020}}]}'
```

```text
1. Can History Be Open Source?
   Rosenzweig et al. 2006 · pp. 117–118 · ABCD2345 · chunk 0.8123
   3 Methods › 3.2 Reconstruction
   zotero://open-pdf/library/items/PDFKEY01?page=117
   matched figure 3
   │ History is written by many hands, and the excerpt of a passage is
   │ wrapped to the width of the terminal.
```

On a terminal the title is bold, the excerpt italic and the link clickable.
`--filter` takes the same filter object as the MCP tool.

It takes no lock and writes nothing but its line of the
[usage log](indexing.md#the-usage-log).
