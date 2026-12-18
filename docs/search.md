---
icon: lucide/search
---

# Search

The MCP tool `zotero_semantic_search` searches the chunks that
[`index sync`](indexing.md) wrote to Qdrant. It answers from the Qdrant payload
alone, without a Zotero request, and every hit carries what is needed to cite
it.

It is a separate tool from `zotero_search_items`, Zotero's own metadata search:
use semantic search for what a paper *says*, and the native search for titles,
authors and exact fields.

## Modes

| Mode | How it retrieves | Best for | `score` |
|---|---|---|---|
| `dense` | nearest chunks by embedding similarity | questions and paraphrases | cosine similarity |
| `keyword` | BM25 over the exact words of the chunk text; never calls the embedding endpoint | symbols, identifiers and exact terms (`g_ij`, a formula's name) | BM25 score |
| `hybrid` (default) | both, fused | everything; it never did worse than `dense` on any kind of query | fused score |

The default is `[search].mode`; a client can override it per call with the
tool's `mode` argument, and [`index eval --mode`](indexing.md#index-eval)
measures one mode against your collection. Scores mean different things in each
mode, so compare them only within one response.

The dense query is embedded with `[embedding].query_prefix` (for Qwen3
embeddings, an instruction describing the task); the keyword query is the raw
text.

On the 48-query evaluation set:

| Mode | recall@10 | MRR |
|---|---|---|
| `dense` | 0.917 | 0.762 |
| `keyword` | 0.979 | 0.802 |
| `hybrid` | 1.000 | 0.802 |

Hybrid recovered the notation, equation and figure queries that dense search
missed. Details and the remaining variants are on the
[Benchmarks](benchmarks.md#hybrid-search) page.

!!! warning "Qdrant 1.20 or newer"

    Keyword and hybrid search use Qdrant's BM25 scoring on a full-text index,
    which needs Qdrant 1.20. On an older server they fail with:

    > keyword and hybrid search need Qdrant 1.20 or newer (server is X); set
    > `[search].mode = "dense"` or upgrade

    Dense search works on any supported Qdrant version.

## Fusion

In `hybrid` mode, Qdrant runs a dense and a keyword search, each returning up
to `candidates` chunks (at least the requested limit) with the same filters,
and fuses the two lists:

- `fusion = "rrf"` (default): reciprocal rank fusion. It uses only the ranks, so
  cosine and BM25 scores need no calibration. `rrf_k` sets its constant; when
  unset, Qdrant's default applies.
- `fusion = "dbsf"`: distribution-based score fusion, which normalises the
  scores of each list before adding them.

`candidates` (default 50, 1-1000) is the length of each list before fusion. On
the evaluation set, DBSF and `candidates = 100` differed from the defaults by
one query's rank, and `rrf_k = 60` was worse.

## The keyword index

Keyword search runs on a BM25 full-text index on `chunk.text`, which
`index sync` creates. It is collection metadata, not part of the points:

- it is created on collections indexed before it existed, without re-indexing
  any point;
- changing `keyword_language` or `keyword_stopwords` re-declares it on the next
  sync, again without re-indexing;
- [`index status`](indexing.md#index-status) reports whether it matches
  `[search]`.

`keyword_language` (default `english`) selects the Snowball stemmer and the
language's stopwords; `"none"` disables both. `keyword_stopwords` adds words to
ignore; the default is a list of LaTeX markup commands that format but name
nothing (`mathbf`, `mathrm`, `boldsymbol`, `left`, `right`, `begin`, `end`,
`quad`, `tag`, …). Math operators such as `frac`, `sum`, `partial` and `sqrt`
are kept. The word tokenizer splits LaTeX into command names and single
letters, so `g_{ij}` matches `g_{ij}` and `\alpha` matches `\alpha_i`.

Only the chunk text is keyword-indexed; titles, headings and enrichment text
are not.

## `zotero_semantic_search`

### Arguments

| Argument | Type | Meaning |
|---|---|---|
| `query` | string, required | What to find. For `dense` and `hybrid` a sentence or question works best; for `keyword` use the exact terms or symbols. |
| `limit` | 1-50, default 10 | Number of passages returned. |
| `mode` | `dense`, `hybrid` or `keyword` | Defaults to `[search].mode`. |
| `item_keys` | list of item keys | Only passages of these parent items. |
| `item_types` | list of Zotero item types | For example `journalArticle` or `book`. |
| `tags` | list of tag names | Items carrying at least one of these tags. |
| `collection_key` | a collection key | Items directly in this collection. Find keys with `zotero_list_collections`. |
| `creator` | string | Full-text match on creator names, e.g. `Lovelace`. |
| `year_from`, `year_to` | integers | Publication year range, inclusive. |
| `include_bibliography` | boolean, default false | Also return reference lists, which are excluded otherwise because they rarely answer a question. |

Filters are combined with AND, and they apply to both branches of a hybrid
search as well as the fused result.

### Hits

Each hit has:

- `score` (see [Modes](#modes));
- `item_key`, `title`, `creators`, `year`, `item_type`: the parent item, ready
  to cite, and to fetch in full with `zotero_get_items`;
- `attachment_key`, `heading_path` and `pages`: where the passage is;
- `text`: the chunk text;
- `references`: equations, figures and tables elsewhere in the document that the
  text cites ("Eq. (3)", "Figure 2"), with their LaTeX or caption and page;
- `resources`: `laboro://` URIs of the passage's pages (as Markdown) and
  images, readable through MCP `resources/read`;
- `links`: Zotero desktop links, described below.

### Zotero desktop links

Every indexed passage stores links that open Zotero desktop on your machine:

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

The server also documents the payload and the filters as MCP resources
(`laboro://docs/semantic/point-schema`, `laboro://docs/semantic/filtering`); see
[MCP clients](mcp-clients.md#resources).
