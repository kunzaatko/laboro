## Context

The MVP produces chunks by packing MinerU blocks up to about 1,800 characters inside a heading section.

Live smoke tests on the "MCP Test" library (microscopy, metabolic modelling and robotics papers) showed three problems:
- Equations are empty under the default `flash` tier.
- Footer boilerplate ("Cite this article as…") ranks high.
- Reference lists dominated results until they were flagged.

This change tunes extraction, chunking and embedding for mathematical and scientific articles and books, keeps every choice configurable, and adds an evaluation command to choose the defaults.

## Evidence

### MinerU 4.4.6 benchmark

The five test PDFs were all parsed locally, with bounded page ranges. The machine was an Apple-silicon Mac with `runtime.device = gpu` (torch/MPS). It was heavily loaded during the run, so the relative ordering of the timings is reliable but the absolute values are inflated.

| Document | Content | Pages |
|---|---|---|
| tang | Monte Carlo note, many display equations | 1-8 |
| gneiting | Scoring rules, math-heavy | 1-8 |
| ruusuvuori | Tables and figures | 1-8 |
| graham | Concrete Mathematics, a book | 300-309 |
| tierney | Scanned, no text layer, math-heavy | 1-6 |

Each cell gives parse seconds per page with `ocr_mode = auto`, followed in parentheses by the number of equation blocks with LaTeX / image-only.

| Doc | flash | basic | standard | advanced |
|---|---|---|---|---|
| tang | 2.9 (0/37) | 23.7 (36/0) | 23.9 (36/0) | 78 (36/0) |
| gneiting | 6.4 (0/36) | 13.8 (38/0) | 21.5 (38/0) | 39 (43/0) |
| ruusuvuori | 1.2 (0/11) | 7.3 (11/0) | 8.0 (11/0) | 23.9 (11/0) |
| graham | 5.7 (0/48) | 28.1 (48/0) | 23.7 (48/0) | 37.6 (54/0) |
| tierney | 12.7 (0/31) | 55 (31/0) | 41.8 (31/0) | 52.5 (30/0) |

The OCR modes, measured on tang and tierney:
- `auto` chose `txt` for the three digital articles and `ocr` for the book and the scan.
- `standard`/`ocr` was identical to `standard`/`auto` on the scan.
- `flash`/`txt` on the scan returned an **empty document** in 0.6 s/page with no error.

Equations:
- `flash` never produces LaTeX.
- `basic` produces token-spaced LaTeX, for example `\int _ { D _ { \hat { p } } }`.
- `standard` and `advanced` produce compact LaTeX and keep `\tag{N}` equation numbers.
- `advanced` found a few more equation blocks, but at 2-3× the cost of `standard`. Whether the extra blocks are real equations or split lines was not verified.

Tables:
- `flash` gave pipe tables on digital PDFs but garbled math tables.
- `basic` and above returned HTML with `rowspan`/`colspan` on the scan, and Markdown on digital PDFs. Captions are in `captions[]`.

Headings:
- `doc_title` is level 1 and every `paragraph_title` is level 2, subsections included, so levels carry no depth.
- `flash` missed some headings.

Page furniture:
- All tiers emit `header`, `footer`, `page_number`, `page_footnote` and `aside_text`. `standard` detects more of them than `flash`.
- Book running headers carry the section title, for example "6.5 BERNOULLI NUMBERS".
- `continues_prev: true` marks a text block that continues the previous page's paragraph.

### Research summary

| Finding | Source | Effect on this design |
|---|---|---|
| Prepending a 50-100 token LLM-generated situating context to each chunk cut top-20 retrieval failures by 35% (dense), and by 49% with contextual BM25. These are the vendor's own corpora, not math. | [Anthropic, Contextual Retrieval](https://www.anthropic.com/news/contextual-retrieval) | Optional `context` enrichment (D7) |
| Dense embedders tolerate raw or messy LaTeX and beat BM25 on math retrieval on average (about 52-55 vs 32 nDCG@10). Cross-encoder rerankers mostly hurt. | [MIRB, arXiv 2505.15585](https://arxiv.org/html/2505.15585v1) | Keep LaTeX verbatim; no reranker |
| LLM-written natural-language "slogans" of theorems embed better than the raw statements. This is indirect evidence for equation explanations. | [arXiv 2602.05216](https://arxiv.org/html/2602.05216v2) | Optional `equations` enrichment, decided by eval |
| Structure-aware chunking never spans sections, isolates tables, and overlaps only when splitting oversized elements. | [Unstructured chunking](https://docs.unstructured.io/api-reference/legacy-api/partition/chunking) | Packing rules (D4) |
| Serialization changes table retrieval. Chunks that repeat the header outperform whole-table chunks. | [arXiv 2604.24040](https://arxiv.org/html/2604.24040v1), [arXiv 2408.17008](https://arxiv.org/html/2408.17008v1) | Markdown tables, header repeated on split (D5) |
| Qwen3-Embedding puts an instruction on the query only, as `Instruct: {task}\nQuery:{q}`. Documents stay bare. | [Qwen3 Embedding, arXiv 2506.05176](https://arxiv.org/pdf/2506.05176) | README query prefix; no document prefix |
| Late chunking needs token-level pooling, which OpenAI-compatible `/embeddings` endpoints do not expose. | [Jina, late chunking](https://jina.ai/news/late-chunking-in-long-context-embedding-models/) | Not adopted |
| Hybrid dense plus sparse (BM25, `modifier: idf`) with RRF fusion is Qdrant's recommended pattern, and is valuable for notation queries. | [Qdrant hybrid queries](https://qdrant.tech/documentation/concepts/hybrid-queries/) | Deferred to `ZoteroMCP-jel.2`, measured by the eval (D9) |

Several values are judgement calls with no primary source:
- the chunk sizes;
- the theorem and proof handling;
- reattaching footnotes;
- merging cross-page paragraphs.

The eval command exists to check them.

## Decisions

### D1. The default tier is `standard` with `ocr_mode = "auto"`

`standard` gives clean LaTeX and tables for about the cost of `basic`. It handles digital articles, books and scans through `auto`. `flash` remains available for equation-light corpora or for CPU-only machines.

When `[mineru].tier` is absent, `standard` is now requested explicitly; previously the server default was used. `just mineru-serve` defaults to the `standard` ceiling.

### D2. The parser keeps every block, and policy lives in the chunker

`document.rs` no longer drops types. It also reads `continues_prev` (default false).

`[chunking].drop` lists the block types the chunker discards:
- default: `header`, `footer`, `page_number`, `aside_text`, `index`;
- `page_footnote` can be added to drop footnotes instead of reattaching them.

`page_markdown` (the page resource) applies the same drop list, so a page reads like the chunks.

### D3. Element policy

| Block type | Policy |
|---|---|
| `header`, `footer`, `page_number`, `aside_text`, `index` | Dropped by default (`drop`) |
| `doc_title` | Resets the heading stack. It is not part of `heading_path`, because the Zotero title already leads the embedded text. |
| `paragraph_title` | Section boundary, never a chunk on its own (see below for its level) |
| `text` | Body text. A block with `continues_prev` is joined to the previous text block with one space. |
| `equation` | LaTeX content, kept verbatim as `$$…$$`. It is grouped with its context (D4). An image-only equation becomes the marker `[equation]` and its image is kept. |
| `list` | One atomic unit, split only between items |
| `table` | Standalone unit, Markdown with its caption (D5) |
| `image`, `chart` | A unit made of captions and footnotes. Consecutive figure blocks on one page form one unit. A figure without captions only attaches its image to the current chunk. |
| `code`, `algorithm` | Atomic unit with its caption |
| `page_footnote` | Appended to the most recent text unit on the same page. If there is none, it is the first unit of the page. |
| `ref_text` | Kept and marked `chunk.bibliography` (unchanged). `bibliography = "drop"` discards it instead. |
| Unknown | Text |

**Heading levels.**
- A numbered heading's depth is taken from its numbering:
  - `2` and `IV.` give depth 1; `2.1` and `A.1` give depth 2; `2.1.3` gives depth 3.
  - `Chapter 6`, `Part II` and `Appendix A` give depth 0.
- Otherwise the heading keeps the MinerU level relative to `paragraph_title`, which is depth 1.
- A single capital letter counts as numbering only when followed by `.` and a digit or a space, so `A Note on …` is not numbered.

### D4. Units and packing

The chunker works in two pure, synchronous passes over the document. First it turns blocks into **units**, each with its block types, pages, boxes and images. Then it packs units into chunks.

**Equation groups.**
- An equation absorbs the immediately preceding text unit in the same section when that text ends with `:` or with no terminal punctuation. Otherwise it absorbs only that unit's last sentence; the rest of the unit stays a separate unit.
- An equation also absorbs the following text unit when it starts with a lowercase letter or with `where`, `with`, `here`, `in which`, `for`, `and` or `such that`.
- Consecutive equations join the same group.

**Theorem-like units.**
- A text block whose first word is one of the following starts a statement unit: Theorem, Lemma, Proposition, Corollary, Definition, Remark, Example, Conjecture, Claim, Assumption, Axiom, Proof (case-sensitive, optionally followed by a number or a parenthesis).
- Following text and equation blocks join it until the next statement or heading. The statement also ends at a block that ends with ∎, □ or `Q.E.D.`, which is included.
- A `Proof` directly after a statement joins that statement when the two fit `max_chars`.

**Packing.**
- Units are packed into a chunk until adding the next unit would exceed `target_chars`.
- Chunks never span a section boundary.
- Tables and figures are **floats**. They are never packed with other units, and they do not interrupt the text flow:
  - a `continues_prev` join, an equation's introduction and an open statement all look past them;
  - the text chunk they interrupt stays open;
  - their own chunks follow that text chunk.

  This was added after the first eval run. MinerU places a float where it sits on the page, often mid-paragraph. With floats in the flow, the paragraph was split into fragments (for example "combine nine images using the Wiener filter:") and short orphan chunks.
- A unit larger than `target_chars` but within `max_chars` is its own chunk.
- A unit larger than `max_chars` is split:
  - text at sentence boundaries, then whitespace, repeating the last sentence of the previous piece as overlap;
  - lists between items;
  - tables by row groups;
  - an equation group at the boundaries of its text parts, never inside an equation;
  - a statement at paragraph boundaries, with its label line (for example `Theorem 2.1.`) repeated at the start of each piece.
- A section's last chunk shorter than `min_chars` is merged into the previous chunk of the same section when the result fits `max_chars`.

Defaults: `target_chars = 1600`, `max_chars = 3200`, `min_chars = 300`. Characters are used rather than tokens to keep the chunker free of tokenizers. At about 4 characters per token these are about 400, 800 and 75 tokens.

### D5. Tables become Markdown

HTML tables (`<table>`, `<tr>`, `<td>`/`<th>` with `rowspan`/`colspan`) are expanded into a grid by a small hand-written scanner. A spanned cell repeats its text in every grid cell it covers. The grid is rendered as a Markdown pipe table whose first row is the header. Markdown tables pass through unchanged. Unparseable HTML is kept as text with its tags stripped.

A table unit's text is its caption lines, the table, then its footnotes. A split piece repeats the caption and the header row.

### D6. Cross-references (`jel.11`)

PDF link annotations are not in MinerU's output, so references are resolved by label within the document:

| Kind | Labels come from | In-text forms recognised |
|---|---|---|
| Equation | `\tag{N}` in its content | `Eq. (N)`, `Eqs. (N)`, `Equation (N)`, `equation (N)`, and a bare `(N)` when N contains a dot or a parenthesised number is directly preceded by `in`, `by`, `from`, `see`, `of` or `and` |
| Figure | A caption starting `Figure N`, `Fig. N` or `FIGURE N` | `Figure N`, `Fig. N`, `Figs. N` |
| Table | A caption starting `Table N` or `TABLE N` | `Table N` |

Only labels that exist in the document are resolved. Objects already contained in the same chunk are skipped.

`chunk.references` holds up to 8 resolved objects, each `{kind, label, page, text}`:
- `text` is the LaTeX for an equation and the caption for a figure or table;
- `text` is truncated to 500 characters.

`chunk.references` is omitted when empty. It is returned on search hits. It is added to the embedded text only when `embed_parts` contains `references`, which is off by default until the eval shows a gain.

### D7. Optional LLM enrichment

`[enrichment]` configures an OpenAI-compatible `/chat/completions` endpoint, for example Ollama `gemma4:e2b` locally, and `targets`, a subset of:
- `context`: one or two sentences situating the chunk in the document. The prompt receives the item title, the heading path, up to `window_chars` (default 6,000) of the chunk's section, and the chunk.
- `equations`: one sentence per equation group explaining in plain words what it states, naming symbols as the context defines them.
- `tables`: one sentence per table on what it reports.
- `figures`: one sentence per figure caption on what it shows. It is text-only from the caption; images are not sent.

The default `targets` is `["context", "equations"]` when the namespace is present. Without the namespace nothing is enriched.

Each request is cached as `<cache_dir>/enrichment/<sha256>.json`. The key is SHA-256 over canonical JSON of the base URL, model, `ENRICHMENT_PROMPT_VERSION`, target, input text and context window.

Requests are sequential, bounded by `timeout_seconds` (default 120), and use temperature 0. A failed request fails that attachment, like an embedding failure.

The outputs are joined into `chunk.enrichment`. It is stored, not returned on hits, and embedded when `embed_parts` contains `enrichment`, which it does by default.

Enrichment is an I/O stage in `sync` between chunking and embedding. It lives in `semantic::enrich` and the chunker stays pure. `extract` does not enrich.

### D8. Embedded text is composed from configurable parts

`[embedding].embed_parts` takes an ordered subset of `title`, `headings`, `enrichment` and `references`. The default is `["title", "headings", "enrichment"]`.

The composed text is the following parts in this order, each on its own line when non-empty, then a blank line, then the chunk text:
1. the title;
2. the heading path joined by ` > `;
3. the enrichment;
4. the references, one line each, `Equation (3): …`.

`document_prefix` is prepended to the whole text as before. `chunk.text` stays the body alone.

The README recommends the query prefix `Instruct: Given a question about a scientific or mathematical text, retrieve passages that answer it\nQuery: ` for Qwen3 embeddings, with no document prefix.

### D9. Evaluation

`zotero-mcp index eval --queries FILE [--limit N] [--json]` reads a TOML file of `[[query]]` tables. Each has:
- `text`;
- `item_key` or `attachment_key`;
- `pages`, the acceptable 1-based pages;
- optionally `contains`, a substring expected in the chunk text, compared with whitespace normalised and case-insensitively;
- optionally `kind`, a free label such as `notation`, `concept`, `table` or `figure`.

Each query runs through the same search path as `zotero_semantic_search` with `limit = N` (default 20). The first matching hit sets the query's rank. A hit matches when it is the same item or attachment, its pages intersect `pages`, and it contains `contains` when given.

The command prints recall@1/5/10/20, MRR, and the per-kind recall@10, plus each query's rank. `--json` prints the same as JSON.

It takes no lock and writes nothing. Different configurations are compared through different config files and collections.

**Choosing the defaults.** The defaults above are the starting point. The implementation evaluates them against:
- the MVP baseline;
- `embed_parts` with `references`;
- enrichment off vs `context` vs `context` plus `equations`;
- `target_chars` 1,000 vs 1,600 vs 2,400.

It uses a query set of at least 40 hand-checked queries over the MCP Test library, at least a third of them notation or equation queries. A default changes only if recall@10 or MRR improves. The query set stays outside the repository, because it describes the user's library. The design's results table is filled in by the implementation.

**Results.**

Setup:
- 48 hand-checked queries over the 7 papers in the MCP Test library: 19 equation, 9 notation, 8 figure, 5 table, 4 method, 3 concept.
- The questions are paraphrased rather than copied from the source wording.
- Every variant uses the `standard` tier, `qwen3-embedding:0.6b`, and the science query instruction from the README.
- Limit 20.

| Variant | Chunks | recall@1 | recall@5 | recall@10 | recall@20 | MRR |
|---|---|---|---|---|---|---|
| MVP chunker (baseline) | 287 | 0.583 | 0.938 | 0.958 | 1.000 | 0.731 |
| **Defaults** (target 1,600 / max 3,200, no enrichment) | 319 | **0.646** | 0.896 | 0.917 | 0.979 | **0.762** |
| Defaults + `references` in `embed_parts` | 319 | 0.625 | 0.917 | 0.938 | 0.979 | 0.751 |
| `target_chars` 1,000 / max 2,000 ¹ | 446 | 0.563 | 0.833 | 0.875 | 0.958 | 0.695 |
| `target_chars` 2,400 / max 4,000 ¹ | 296 | 0.604 | 0.875 | 0.896 | 0.958 | 0.718 |
| Defaults + enrichment `context` + `equations` (`gemma4:e2b`) | 319 | 0.563 | 0.917 | **0.958** | 0.958 | 0.726 |

¹ Indexed before the floats rule in D4. Compare them with the defaults as they were then: recall@10 0.917, MRR 0.726. Both sizes are below that.

Per kind, recall@10 for the defaults is:

| Kind | Recall@10 |
|---|---|
| equation | 0.947 |
| notation | 0.889 |
| figure | 0.875 |
| table | 1.000 |
| method | 1.000 |
| concept | 0.667 |

Reading:
- **The new chunker ranks the right passage higher.** Against the baseline, recall@1 rises from 0.583 to 0.646 and MRR from 0.731 to 0.762. Eight queries improve their rank, six of them to rank 1. Most of them ask about equations, and they gain because the equation now shares a chunk with its introducing sentence and its "where …" definitions.
- **Some queries get worse.** recall@10 falls by two queries, both of which lose ground on LaTeX-heavy equation groups (q24, q26). One notation query (q9) drops out of the top 20. A 0.6B embedder gives little weight to an equation group made mostly of symbols. Hybrid sparse retrieval (`jel.2`) and enrichment target these cases.
- **Embedding `references`.** It recovers one concept query (rank 12 to 4) but lowers recall@1 and MRR. It stays off by default and is documented as an option.
- **Chunk size.** Both 1,000 and 2,400 characters are worse than 1,600 on every metric, so the default stays.
- **Enrichment.** Enrichment fixes the hard cases: q26 moves from rank 7 to 1, q19 from 12 to 4 and q24 from 13 to 9, and recall@10 returns to the baseline's 0.958. It also moves seven rank-1 hits to rank 2, so recall@1 and MRR fall below the defaults. The likely cause is the `context` sentences: neighbouring chunks of one section get near-identical summaries, which makes them harder to tell apart.

It also costs about 25 s per request with `gemma4:e2b` on a laptop: 158 chunks took 65 minutes. It therefore stays off by default. The README describes it as an option for libraries where missing a passage costs more than ranking it second. An `equations`-only run and a larger chat model were not measured; `ZoteroMCP-jel.13` tracks them.

### D10. Fingerprint and versions

The fingerprint gains:
- a `chunking` object: `drop`, `bibliography`, `target_chars`, `max_chars`, `min_chars`;
- `embed_parts`;
- `enrichment`: `{base_url, model, targets, window_chars, prompt_version}`, or null.

`CHUNKER_VERSION` becomes "3" and `PAYLOAD_VERSION` becomes "4". The point-schema documentation resource lists `chunk.references` and `chunk.enrichment`.

### D11. Empty extraction fails the attachment

If an attachment yields zero chunks after the policy is applied, the attachment fails with a message that names the tier and `ocr_mode`, suggests `ocr_mode = "auto"` for scanned PDFs, and leaves its existing points untouched.

## Risks / Trade-offs

- **Cost.** `standard` is 3-8× slower than `flash` per page. A large library takes hours on first sync; results are cached, so this is a one-time cost. The README says how to choose `flash`.
- **Heuristics.** Equation grouping, statements and references are language- and style-dependent heuristics (English labels). They fail soft: a missed group is ordinary packing, and a missed reference is no reference.
- **Enrichment.** Enrichment multiplies indexing time by roughly one LLM call per chunk, and can hallucinate. It is off by default, cached, never shown as the passage text, and only kept as a recommendation if the eval shows a gain.
- **Re-indexing.** Upgrading re-extracts the whole library, because the default tier changes.
- **Hybrid sparse retrieval** is out of scope (`jel.2`). The per-kind eval numbers for notation queries are the evidence for or against it.
