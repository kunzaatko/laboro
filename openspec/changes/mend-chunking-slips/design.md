## Context

Every rule here is decided from MinerU's block types, their order, pages and boxes, never from one paper's strings. The PLOS ONE paper of the pipeline snapshots found the issues; synthetic unit tests pin each rule. Before and after on that paper: 59 chunks and 31 elements, then 58 chunks and 30 elements (two front-matter chunks for three, the `(13a)` run made one element, fragment chunks joined), and context-note requests 50 to 47.

## Decisions

### D1. Front matter (nb7.1)

A document opens with its title when no heading precedes its first `doc_title`. Then the front matter is everything before the first heading of the title's page, or, when an abstract heading (`Abstract`, `Summary`, numbering ignored) follows that heading on the same page, everything before the abstract heading; with no heading on that page, the whole page. It never extends past the title's page, so a document without headings keeps its body.

The front matter is one section with an empty heading path: `doc_title` and `paragraph_title` blocks in it are text lines (so `OPEN ACCESS` opens no section and the title is kept), and its units pack like any others. Its chunks are embedded, since authors and affiliations are searchable facts, but the `context` target skips them: a note situating an author list says nothing.

Alternatives: a `[chunking] front_matter = "flag" | "drop"` setting with a payload flag and a search exclusion, like the bibliography, was not taken: it adds a setting, a payload field and a filter for little gain, and a misplaced boundary (an IEEE-style abstract without a heading is front matter by this rule) would then hide body text. Skipping only the context note keeps a wrong boundary cheap. A drop setting can follow if front matter proves to crowd results.

### D2. The title (nb7.2)

Heading paths keep naming real sections: the outline's section `0` (text before the first heading) has none, and hits resolve their section by heading path. Giving front-matter chunks the title as a heading would break that lookup and repeat the `title` context line (the Zotero title) that chunk and element vectors already have. Instead the title text, which was dropped, is now the front matter's first line. A later `doc_title` still resets the heading stack.

### D3. Unmarked continuations (nb7.3)

MinerU sets `continues_prev` only on some continued paragraphs: in the paper, five sentences broken by a page or a figure were not marked. A text block that starts with a lowercase letter joins the last paragraph of the flow (floats skipped) when that paragraph ends without `.`, `!`, `?` or `:` and both are body or both bibliography. The short-tail merge was not extended to inner chunks: it would hide the broken sentence, not mend it.

### D4. Lead-ins after equations (nb7.4)

The text after an equation group continued the group, so the sentence leading into the next equation ended the previous unit and could end another chunk. Now that text's last sentence starts the next equation's group, as the last sentence of a paragraph does. When the text is one sentence that ends without terminal punctuation, it both continues the group and leads in, and the next equation joins the same group.

### D5. Document normalisation (nb7.5, nb7.6)

One pass over the blocks, before units and labels:

- A text block that is only an equation number (`(13a)`, `(2.1)`, `(A.3)`), right after an equation with LaTeX and no tag (blocks of the drop list ignored), becomes that equation's `\tag{…}` and is removed. Runs, labels and references then see a tagged equation.
- A block (other than images, charts and tables) at least half inside the box of an image or chart block of the same page is text drawn in the figure, detected as its own block, and is removed.

Not fixed in nb7.6: panel captions (`φ=0`, `(b)` in Figure 3) and equation blocks between a figure's panels. MinerU gives them as captions or blocks of individual panels; by type, order and position they are indistinguishable from real sub-captions such as `(a) Training loss` below a panel, and grouping panels into one region needs the panels after them. No rule found was robust enough.

### D6. Element prompts (nb7.7)

`Chunk::element_range` locates an element in its chunk text: the `$$…$$` blocks of a run (their LaTeX, one per line, is the content) or a figure's or table's content. The element prompt's context window replaces that range by `[` + the element's heading + `]` and centres on it; the element follows once in its `<latex>`, `<caption>` or `<table>` block. When the range is not found (the first piece of a split table), the window is unchanged. Element prompt version 4.

## Risks

- D1 treats an abstract without its own heading (IEEE style) as front matter: it is still embedded but gets no context note.
- D3 joins a lowercase block to a paragraph that ends without punctuation for another reason (a list lead without a colon); both stay in one chunk, which is rarely wrong.
- D5's figure rule trusts MinerU's boxes: a figure box drawn over body text would remove that text.
