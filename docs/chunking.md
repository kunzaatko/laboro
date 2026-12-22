---
icon: lucide/scissors
---

# Chunking and enrichment

A search hit is a chunk: a passage of a few paragraphs. How the chunks are cut
decides what search can find, so Laboro cuts along the structure of a
scientific document rather than at a fixed length. The chunker works on the
blocks of MinerU's `structured_content.json` and is deterministic; the same
PDF, tier and settings always give the same chunks.

## How documents are chunked

- **Page furniture is dropped.** Running headers, footers, page numbers, margin
  notes and book indexes are discarded (`[chunking].drop`). Footnotes are
  attached to the text of their page. Paragraphs continued on the next page or
  after a figure are joined, and text drawn inside a figure (panel letters,
  axis labels) is left out.
- **Front matter stays together.** When a document opens with its title, what
  comes before the first heading of the title's page (or before an `Abstract`
  heading on that page) is front matter: the title, authors, affiliations and
  journal notes form chunks without a heading path and get no context note.
- **Sections never share a chunk.** Heading depth comes from the numbering:
  `2.1` is under `2`, and `Chapter 6`, `Part II` and `Appendix A` are top-level.
  Each chunk records its heading path, such as
  `3 Methods > 3.2 Phase estimation`.
- **Equations keep their context.** Display equations are kept as LaTeX,
  together with the sentence that introduces them and the "where …" sentence
  that defines their symbols. Consecutive equations stay together, and an
  equation number MinerU returned as separate text, such as `(13a)`, becomes
  the equation's tag.
- **Statements stay whole.** Theorems, lemmas, propositions, corollaries,
  definitions, remarks, examples and their proofs, as well as lists and code,
  stay in one chunk when they fit.
- **Tables and figures are floats.** Tables become Markdown with their caption
  (a spanned cell's text once; when group rows such as `Variance` over several
  columns come first, the column names are the header and the group rows
  follow it); figures become caption chunks. Neither is packed with other text, and neither
  splits the paragraph around it, wherever MinerU placed it on the page.
- **References are resolved.** In-text references such as "Eq. (3)", "Eq 3",
  "Fig 2", "Figure 2", "Table 1" or "Tables 1 and 2" are resolved within the
  document and returned on hits as `references`, with the equation's LaTeX or
  the caption and its page.
- **Figures and tables go where they are discussed.** A figure or table that
  the text mentions in exactly one paragraph moves right after that paragraph,
  wherever the layout put it, and joins its chunk when both fit `max_chars`
  (else it starts the next chunk). Mentions in captions, tables and the
  bibliography do not count; elements mentioned more than once or not at all,
  and equations, stay where they stand.
- **Bibliographies are flagged.** Reference lists are kept but marked, and
  search excludes them unless `include_bibliography` is set.
  `bibliography = "drop"` discards them instead.

### Sizes

Units (paragraphs, equation groups, statements, lists) are packed into a chunk
until the next one would exceed `target_chars`. A unit larger than
`max_chars` is split: text at sentence boundaries (repeating the last sentence
as overlap), lists between items, tables by row groups with the caption and
header repeated, statements at paragraph boundaries with their label repeated.
An equation itself is never split. A section's last chunk shorter than
`min_chars` is merged into the previous one when the result fits.

| Key | Default | About |
|---|---|---|
| `target_chars` | 1600 | 400 tokens |
| `max_chars` | 3200 | 800 tokens |
| `min_chars` | 300 | 75 tokens |

Sizes are in characters, so the chunker needs no tokenizer. Both 1,000 and
2,400 characters retrieved worse than 1,600 on the evaluation set (see
[Benchmarks](benchmarks.md#chunking)).

The quality of the chunks depends on the MinerU tier: `flash` produces equations
as images only, so their text is lost to search. See
[the tier table](getting-started.md#the-mineru-tier).

## What is embedded

Each chunk-level vector (`[vectors.NAME]` with `level = "chunk"`) composes its
own text from the chunk: the `context` lines, always in this order and each on
its own line, then a blank line, then the chunk text:

1. `title`: the item's title;
2. `abstract`: the item's abstract;
3. `headings`: the heading path joined by ` > `;
4. `enrichment`: the enrichment sentences, when enrichment is configured;
5. `element_descriptions`: the descriptions of the chunk's equations, figures
   and tables (the enrichment targets `equations`, `figures` and `tables`), one
   per line, for example `Equation (3): …`;
6. `references`: the resolved references, one per line, for example
   `Equation (3): …`.

The default is no context; the sample's `body` vector uses
`["title", "headings", "enrichment"]`. `references` lowered first-place
ranking on the evaluation set; try it if your queries ask about what a passage
refers to. `blocks` keeps only the chunk's parts of the listed MinerU block
types (for example `blocks = ["equation"]` for a vector of the equations
alone); a chunk with nothing left gets no value for that vector. The
endpoint's `document_prefix` is put in front of a dense vector's whole text.
The stored `chunk.text`, and what hits return, is always the chunk text alone.

A document-level vector (`level = "document"`) composes one text per Zotero
item from its `fields`, one `field: value` line each (fields without a value are
left out), for example the title and abstract.

### Equations, figures and tables

Element-level vectors (`level = "equation"`, `"figure"` or `"table"`) give one
point per element of a PDF, built from the same blocks as the chunks, so an
element and the chunk holding it agree:

- an **equation** is a run of consecutive display equations (MinerU
  `equation` blocks with LaTeX and no other block between them, as MinerU
  often splits an aligned system): its `content` is the LaTeX, one block per
  line, and its `labels` the `\tag`s;
- a **figure** is an `image` or `chart` block with a caption; panels captioned
  `(a)`, `(b)` before the block whose caption names the figure are joined with
  it, and its `image` is that block's image;
- a **table** is a `table` block with text; its `content` is the caption, the
  table as Markdown and its footnotes.

`labels` is a list for every kind, numbers without parentheses. Bibliography
chunks hold no elements.

A vector composes its `context` lines (`title`, `abstract`, `headings`,
`preceding`), a blank line, then its `parts` in the configured order, separated
by a blank line. `preceding` is the text just before the element in its block
or the block before (not a table, figure or code), from the last sentence
boundary and at most 300 characters, whatever the chunk sizes: for an
equation, usually the sentence that introduces it ("The loss is defined as"). For
example, `parts = ["description", "content"]` with
`context = ["headings", "preceding"]` embeds an equation as its section, the
sentence before it, its description and its LaTeX. A dense equation vector
must include the `description`; LaTeX alone embeds poorly (see
[Benchmarks](benchmarks.md#element-points)), but a BM25 vector may index it.

Every element point records the point ID of the chunk that holds it
(`index.chunk_id`; the first chunk, for a table split across chunks), so a
search that matches it returns that chunk. Blocks without text (an equation
MinerU returned only as an image, a captionless panel) make no element.

For Qwen3 embedding models, leave `document_prefix` empty and keep the default
`query_prefix`, an instruction for the query side only:

```toml
query_prefix = "Instruct: Given a question about a scientific or mathematical text, retrieve passages that answer it\nQuery: "
```

Other models want other prefixes; `nomic-embed-text`, for example, expects
`search_document: ` and `search_query: `.

## Enrichment

Enrichment asks a chat model for a short text per chunk or element, and
vectors embed it with the chunk or element. It is never shown as the chunk's
text and is not returned on hits (element descriptions are, with the
`matched` elements of a hit). Each target has its own table and names a
`[models.NAME]` chat model, so a target can use a small local model and
another a hosted vision model:

| Target | The model writes | Used by |
|---|---|---|
| `context` | one or two sentences on where a passage sits in the paper; the prompt gets the title, the heading path, up to `window_chars` (default 6,000) of the section and the passage | chunk vectors with `enrichment` in their `context` |
| `equations` | per run of display equations: what the equations express and what each symbol means, in plain sentences | the equation's `description` part; chunk vectors with `element_descriptions` |
| `figures` | per figure: the chart type, axes and units, key values and trends, and what the figure answers; from the figure's image when the model has `vision = true`, else from its caption | the figure's `description` part; chunk vectors with `element_descriptions` |
| `tables` | per table: what it compares and its main finding | the table's `description` part; chunk vectors with `element_descriptions` |

Context notes are written per region, not per chunk: each section is split at
paragraph boundaries into the fewest near-equal passages of at most
`region_chars` (default 3,200), and a chunk takes the note of the passage
holding most of its text. Element windows are cut from the section's
paragraphs too, so changing chunk sizes re-embeds but sends no enrichment
request.

The element targets get the title, the heading path, up to `window_chars`
(default 1,500) of the section text around the element, in which the element
and the other figures and tables are marked as `[Equation (3)]` or
`[Table 2]`, the sentences that mention the element elsewhere (at most three,
400 characters each, those not already in the window), and the element itself.
Windows end between paragraphs, table rows or sentences. Each
element is described once, and the description serves both its own point and
the chunk that holds it. Enrichment is off without any `[enrichment.TARGET]`
table. It works with any OpenAI-compatible `/chat/completions` endpoint, for
example Ollama:

```toml
[models.local]
base_url = "http://localhost:11434/v1"
model = "gemma4:e2b"

[enrichment.context]
model = "local"

[enrichment.equations]
model = "local"
```

A figure is sent as its image crop from the MinerU result (an `image_url`
part with a data URL) only to a model with `vision = true`;
`[enrichment.figures]` on a model without it fails at load. `reasoning_effort`
is sent as is: hosted reasoning models think by default, which multiplies the
output tokens and the time of a three-sentence description, so set it to the
lowest value the model accepts (`"none"` where allowed). An answer that
reaches `max_output_tokens` (default 4096, reasoning included), usually a model
repeating itself, is dropped and noted; it stays cached, so it isn't paid for
again. A hosted model
receives your papers' text, and for figures their images.

Requests use temperature 0 and are cached in `<cache_dir>/enrichment`, keyed by
the target, the model name (or its `cache_as`), the reasoning effort, the prompt
version, the window and the input (with the image bytes), so indexes share descriptions, a re-index with the
same settings costs nothing, and changing one target's model regenerates only
that target. A failed request fails that attachment, which the next sync
retries.

### When to use it

On the evaluation set, the element descriptions folded into the chunk vector
(`element_descriptions` in its `context`) are what helps: recall@1 rose from
0.667 to 0.750, and to 0.771 with the `context` note as well, on equation,
figure and table queries alike (see
[Benchmarks](benchmarks.md#enrichment-per-target)). The context note alone
moved about one query. A small local model (`gemma4:e2b`) and a hosted one
(`deepseek-v4.1-flash`) gave descriptions of the same value; the difference is
time. Enriching eight papers took the hosted model about two minutes and
$0.074 for 445 requests, while a laptop needs hours for the `context` target
alone (124 minutes for seven papers with `gemma4:e2b`).

A reranker (see [Search](search.md#rerank)) reads the folded descriptions
too, and gained more than enrichment did. Check the effect on your library
with [`index eval`](indexing.md#index-eval) on a vector with and one without
the descriptions before enriching the whole library.
