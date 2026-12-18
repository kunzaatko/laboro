## Phases

Each phase adds an index or vectors and a profile, and is scored with `index eval --all-profiles` on queries of the matching `kind`. A phase that does not improve its query kind is documented and not made a default.

1. **Element points, text only.** Equation, figure and table points, with `content`, `description` and `context` vectors. This needs only the existing `openai` adapter and per-element enrichment.
2. **Image vectors** on figure and table points (multimodal endpoint).
3. **Multivector rescoring:** ColBERT over chunks, as a rescore stage in a hybrid profile.
4. **Page points:** page text vector; page image vector or ColPali multivector over rendered pages.

## Decisions

### D1. Elements come from the chunker's units

The chunker already keeps each display equation, figure and table as an atomic unit, with its label, LaTeX or caption, image entry, page and box (see `science-aware-chunking`), and resolves cross-references to them. Element points reuse those units, so an element point and the chunk that contains it agree. The chunk's ordinal goes in the element payload for parent-child lookup.

### D2. Descriptions are enrichment

A new enrichment target `elements` asks the chat model to describe each equation (variables and what it expresses), figure (what is plotted and the takeaway) and table (what it compares). The answer is cached per element, keyed like chunk enrichment.
- **Where descriptions go:** in an element vector's `description` part.
- **Optionally also in the chunk:** `context = ["element_descriptions"]` folds them into chunk vectors too, so the eval can compare a separate point with the folded variant. The research input names that comparison.
- **Keyword search keeps the symbols:** the raw LaTeX stays in `content` and in `bm25` vectors.

### D3. Adapters declare capabilities

| Adapter | Dense text | Dense image | Multivector | Sparse | Rerank |
|---|---|---|---|---|---|
| `openai` | yes | with `image_input = "chat"` (vLLM) | no | no | no |
| `jina` | yes | yes | yes (text, image) | no | yes |
| `voyage` | yes | yes (multimodal) | no | no | yes |
| `cohere` | yes | yes | no | no | yes |
| `tei` | yes | no | no | yes (SPLADE) | yes |

Verify each row against the provider's current API before implementing its phase. Configuration validation uses the table: an `image` vector on an adapter without image support fails at load, naming both.

### D4. Multivectors only rescore

Multivectors are large: one vector per token or image patch, so a ColPali page is about 1,000 vectors of 128 dimensions.
- **Storage:** they get `MaxSim` comparison and `hnsw_config.m = 0`, so no graph is built.
- **Querying:** a profile uses one in `rescore = { vector, candidates }`. The prefetch stages produce candidates, and the multivector orders them. Qdrant's Query API does this in the same request.
- **Disk:** the embedding cache stores multivectors too, so a rebuild sends nothing. The size estimate goes in the docs.

### D5. Page images: render locally

Page points need page images, and MinerU's result has figure crops only.

Options:
- **(a)** A PDF renderer in Laboro. `pdfium-render` needs a pdfium library on the machine; a pure-Rust renderer avoids that, but its rendering quality must be checked.
- **(b)** A MinerU option that returns page renders, if MinerU 4.x offers one.
- **(c)** Leave page images to a later change and ship page text points only.

Recommendation: (c) first, then evaluate (a) against (b) when phase 4 starts. This is the open question of this change.

### D6. Profiles for the model

`config init` adds commented examples, and the docs suggest descriptions:
- `equations`: "an equation or formula by what it computes";
- `figures`: "a figure or table by what it shows; hits link the image";
- `pages`: "a page by its visual layout or diagrams".

The retrieval-profiles resource marks which hits carry images.

## Risks

- **Cost:** per-element enrichment multiplies LLM calls by the number of elements. The `elements` target is opt-in, and its eval decides whether it stays.
- **Provider drift:** provider APIs change, and adapters are small and tested with httpmock plus one live smoke test each.
- **Storage:** image and multivector storage dominate, as in D4.
