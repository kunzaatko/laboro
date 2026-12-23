---
icon: lucide/house
title: Laboro
---

![Laboro: Zotero research workflows over MCP, with a semantic index of your library's PDFs](assets/banner.png){ width="100%" }

Laboro gives an AI assistant your Zotero library. It is one Rust binary with two
jobs:

- **`laboro mcp`** serves Zotero read and write tools over the
  [Model Context Protocol](https://modelcontextprotocol.io), plus
  `zotero_semantic_search`, which finds passages in your PDFs, or whole papers,
  by meaning, by exact words and symbols, or both, with retrieval profiles you
  define.
- **`laboro index`** builds that search index. It parses the PDFs of your
  library with a [MinerU](https://github.com/opendatalab/MinerU) server, cuts
  them into chunks along their structure (sections, equations with their
  context, theorems, tables, figures), embeds the chunks (and each item's
  metadata) with OpenAI-compatible endpoints such as
  [Ollama](https://ollama.com), and writes them to
  [Qdrant](https://qdrant.tech) collections, one per configured index.

Laboro is built for mathematical and scientific papers and books: equations stay
LaTeX, together with the sentence that introduces them and the "where …"
sentence that defines their symbols, and keyword search matches notation such as
`g_{ij}` that embeddings miss.

![laboro index sync indexing seven papers: extraction, enrichment and embedding run at once, each with its own bar](assets/demo/sync.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers.*

## The pipeline at a glance

```mermaid
%%{init: {"flowchart": {"wrappingWidth": 400}}}%%
flowchart TB
    subgraph idx ["<code>laboro index sync</code>"]
        direction TB
        zotero("<b>Zotero</b><br/><i>PDFs + item data</i>") --> mineru("<b>MinerU</b><br/><i>parse (cached)</i>")
        mineru --> chunk("<b>chunk + enrich</b><br/><i>(cached)</i>")
        chunk --> embed("<b>embed per vector</b><br/><i>(cached)</i>")
    end
    embed --> qdrant[("<b>Qdrant</b>")]
    subgraph srch ["<code>zotero_semantic_search</code>"]
        direction TB
        client("<b>MCP client</b>") --> profile("<b>retrieval profile</b>")
    end
    profile --> qdrant
    click mineru href "getting-started/#start-qdrant-and-mineru"
    click chunk href "chunking/"
    click embed href "configuration/#vectorsname"
    click client href "mcp-clients/"
    click profile href "search/#retrieval-profiles"
    classDef default rx:14,ry:14
    style idx rx:14,ry:14
    style srch rx:14,ry:14
```

[How indexing and search fit together](concepts.md) explains each step and the
configuration behind it.

Qdrant is the only index state; there is no local database. Every point carries
a fingerprint of what produced it, so an interrupted `index sync` is simply run
again and converges, and a configuration change re-indexes exactly what it
affects. MinerU results, enrichment outputs and embeddings are cached on disk,
so each PDF is parsed once and each text embedded once.

## Where to go next

<div class="grid cards" markdown>

-   **Getting started**

    ---

    Install Laboro, start Qdrant and MinerU, and index your first collection.

    [:octicons-arrow-right-24: Getting started](getting-started.md)

-   **How it fits together**

    ---

    Endpoints, vectors, indexes and profiles; how a paper becomes points and a
    query becomes hits.

    [:octicons-arrow-right-24: How it fits together](concepts.md)

-   **Configuration**

    ---

    Where the configuration file lives, every key with its default, and the
    environment variables that override them.

    [:octicons-arrow-right-24: Configuration](configuration.md)

-   **Indexing**

    ---

    `index extract`, `sync`, `rebuild`, `status` and `eval`: selectors, dry
    runs, deletions and progress output.

    [:octicons-arrow-right-24: Indexing](indexing.md)

-   **Search**

    ---

    Dense, keyword and hybrid search, fusion, and the filters of
    `zotero_semantic_search`.

    [:octicons-arrow-right-24: Search](search.md)

-   **Chunking and enrichment**

    ---

    How a paper becomes chunks, and when optional LLM enrichment is worth its
    cost.

    [:octicons-arrow-right-24: Chunking and enrichment](chunking.md)

-   **MCP clients**

    ---

    Connect Claude Code, Claude Desktop or any other MCP client.

    [:octicons-arrow-right-24: MCP clients](mcp-clients.md)

-   **Benchmarks**

    ---

    MinerU tier timings and the retrieval evaluation behind the defaults.

    [:octicons-arrow-right-24: Benchmarks](benchmarks.md)

-   **Development**

    ---

    Building, testing and releasing Laboro.

    [:octicons-arrow-right-24: CONTRIBUTING.md](https://github.com/kunzaatko/laboro/blob/trunk/CONTRIBUTING.md)

</div>

The design, module boundaries and invariants are in
[`ARCHITECTURE.md`](https://github.com/kunzaatko/laboro/blob/trunk/ARCHITECTURE.md).
