## Context

The MCP server reads documents only from the MinerU result cache (`structured_content.json`, `markdown.md`, `images/`). The chunker already derives a heading path for every chunk from that file: `units::heading_depth` takes the depth from the heading's numbering (`2.1` is depth 2, `Appendix A` is 0) and falls back to the level MinerU reports; a `doc_title` resets the path. Chunk payloads carry `heading_path`, `pages`, `zotero.attachment.key` and `zotero.attachment.md5`. Item reads go through the selected read service (local API first); the Zotero web API caps a page at 100 results.

## Goals / Non-Goals

**Goals:** a model can go from a search hit to more context in steps whose cost it sees before taking them; one tool covers every document read for clients without resource support; fewer and smaller calls for items and collections.

**Non-Goals:** fixing MinerU's heading levels; page images; new index content or a re-index; a raisable limit.

## Decisions

### D1. The section tree reuses the chunker's headings

`semantic::mineru::outline` builds the tree from the parsed document with the chunker's `clean_heading` and `heading_depth`. A heading closes every open heading of the same or greater depth, exactly as the chunker's path does (a `doc_title` closes all of them), so a chunk's `heading_path` names one node. Positions count siblings from 1: `2.3` is the third child of the second top-level heading; the text before the first heading (title block, abstract) is section `0`. The printed heading stays as MinerU extracted it.

### D2. Returned Markdown is MinerU's Markdown

The text of a section, a page or the document is a slice of MinerU's `markdown.md`, never a re-rendering of blocks. Each block of `structured_content.json` that MinerU writes to the Markdown (page furniture is not written) is anchored to the paragraph of `markdown.md` that starts with it: the paragraph within the next few that contains, near its start, the block's leading text (its image path for images and charts, a caption first for tables). Blocks that continue a paragraph and blocks without a match stay in the span of the block before. A section's own text runs from its heading's paragraph to the next heading's; section `0` starts at the beginning; a page runs from its first anchored block to the next page's. So the sections' own texts, and the pages, each concatenate to the whole document. The only changes the server makes are the image links (D5) and what it adds around the slice: subsection summaries, the continuation notices. The contract is equivalence with MinerU's Markdown (same blocks, order and content; formatting whitespace may differ) for the `standard` tier; because the server slices, a contract test on a standard-tier fixture can undo exactly those changes and compare bytes, which implies equivalence without a Markdown parser.

### D3. Sizes and counts are disclosed before reading

An outline entry shows its position, printed heading, page range, the size of the section with its subsections (characters of the Markdown the server would return, and tokens as characters / 4, marked `≈`), the size of its own text when it has subsections, and how many images, tables and display equations it holds (counts only). The outline header gives the size of `document` and of Zotero's `fulltext` when Zotero has one, the page count and the same counts for the whole document. `sections/{section}` returns the section's own text, then a list of its subsections with the outline's summary line; nothing is inlined from below, the model descends explicitly.

### D4. Hits link their section at read time

Chunk payloads already carry the heading path, so no payload change or re-index is needed: after a search the MCP adapter resolves each chunk hit's section from the attachment's cached extraction (cache key from the payload's `md5` and the configured MinerU options) and adds its URI as `section`. Several nodes with the same path are told apart by the chunk's first page. A cache miss leaves `section` out. Document points carry no attachment, so the adapter lists each document hit's PDF attachments through Zotero (one request per hit) and adds `attachments` with their outline URIs. The CLI search keeps payload-only hits.

### D5. Images are resource links

In all Markdown the server returns from an extraction, MinerU's relative image links (`](images/{name})` and `src="images/{name}"`) become the resource URI `laboro://attachments/{key}/images/{name}`. The alt text stays MinerU's; the caption is the paragraph MinerU writes next to the image. Pages and sections are slices of the rewritten document, so they show the same links.

### D6. One limit, a continuation, no raising

`[mcp].max_response_chars` (default 20000, at least 1000) caps every content response: document, fulltext, outline, section, pages, from the tool and from resources. The tool has no parameter to change it. A cut ends at the last blank line (block boundary) inside the window, else the last line break, else the last whitespace, else at the limit; the response then ends with a notice giving the characters shown, the total and the continuation. A read with an offset starts with a line saying where it continues. Offsets are character positions in the full content, not counts.

### D7. Continuation URIs use a query

rmcp 3.14 treats `uriTemplate` as an opaque string and hands `resources/read` the raw URI, so the server parses the query itself. Templates use RFC 6570 form-style query expansion: `laboro://attachments/{attachment_key}/document{?offset}`; the continuation is `…/document?offset=19850`. The query accepts only `offset`; anything else is not found. A path form (`…/document/from/{offset}`) was not needed.

### D8. One implementation for the tool and the resources

`delivery::mcp::reading` resolves the attachment, loads the cached extraction (parsed documents are kept for the last few attachments in memory) and produces the full Markdown of a part; the tool and the resources then cut it with the same function and differ only in how they name the continuation. `zotero_read_document` takes a flat `attachment_key`, `part`, `section`, `pages` (`{start, end}`, 1-based inclusive, `end` defaulting to `start`) and `offset`. `metadata` returns the attachment record (it replaces the former `metadata` and `file_reference` modes, which returned the same record). A key of a regular item reads its first PDF attachment, which replaces the former `parent_item` target.

### D9. Collections as one tree

`zotero_list_collections` reads every collection (pages of 100 until `Total-Results` or a short page), builds the tree in memory (children sorted by name, orphans whose parent is missing become roots) and returns nested nodes with key, name, parent, item count (`meta.numItems`) and children. `parent` returns that collection's subtree; an unknown key is invalid. `include_trashed` adds `includeTrashed=1`, declared on `listCollections` in the OpenAPI document.

### D10. Offset paging

`offset` (default 0) and `limit` (default 50, capped at 100) replace the cursor. The response `page` carries `offset`, `returned`, `total` (Zotero's `Total-Results`) and `next_offset`, which is `offset + returned` when results remain and absent at the end. Advancing by the returned count, never by the requested limit, removes the skipped pages.

### D11. Item summaries

Search results and `zotero_get_items` return the same summary: key, citation key, title, `creators` (Zotero's creator summary, e.g. `Doe et al.`), year, item type, DOI, collection keys, tag names, parent key for child items, PDF attachments and the `zotero://select` link (the link builder of the search payload). PDF attachments come from one children request per item that has children; each lists key, title, `pages` (from the cached extraction, when there is one), `extracted` (a cached extraction exists, so outline and sections can be read) and the outline URI. Whether an attachment is in a Qdrant index is not reported: it would need a Qdrant request. `include` adds `fields` (the full Zotero data), `notes`, `attachments` (all attachment records) and `fulltext`; for search results only `fields`.

## Risks / Trade-offs

- A search now reads the cached extraction of every attachment among its chunk hits, and a search of documents lists their attachments through Zotero; both are bounded by the hit limit and the in-memory cache covers the reads that follow.
- Item summaries cost one children request per item with children; the local API answers them in milliseconds, the web fallback is slower.
- A heading that MinerU or the numbering heuristic places at the wrong depth puts sections at the wrong place in the tree, as it does for chunk heading paths.
- Section positions depend on the cached extraction; a re-extraction with different headings renumbers them, so URIs are not stable across re-extractions.
