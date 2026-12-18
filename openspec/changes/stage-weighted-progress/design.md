## Decisions

### D1. Measure, never assume

Every estimate comes from the run: no default weights, rates or seconds per page. A bar whose time cannot be estimated yet shows a moving wave instead of a bar (indeterminate), and its time left is blank. MinerU reports no progress within a document (checked in its source, see the implementation notes), so a document's extraction counts when its result arrives.

### D2. Stage bars

| Bar | Counts | Time left, once one unit has completed |
|---|---|---|
| extract | pages extracted of pages to extract | mean seconds per page of finished tasks (from MinerU starting to parse to the result) × pages left ÷ tasks running at once (`[mineru].concurrency`, at most the documents left) |
| enrich | requests done of requests queued so far | mean working time per request (from its start to its answer, not time spent waiting in the queue) × requests left ÷ `[enrichment].concurrency` |
| embed | chunks embedded of chunks queued so far | mean working time per chunk (a batch's time divided over its chunks) × chunks left ÷ `[embedding].concurrency` |

A queue that has received nothing yet shows the wave. Writing has no bar: the Qdrant upsert of an attachment's points and the deletion of its stale points take milliseconds.

### D3. Overall row: share of the estimated total time

The stages form a pipeline, so the time left is composed from the end of the previous stage:

- `extract_end` = the extraction time left.
- For enrichment: the requests still to come = queued and not done + pages not yet extracted × the mean requests per extracted page; `enrich_end` = max(`extract_end` + the enrichment of the last extracted document, all enrichment still to come at its rate).
- Embedding the same after enrichment (chunks per page), giving `embed_end`.
- Time left = the end of the last stage that runs. Stages a run does not have are skipped; a stage whose rate is not measured yet makes the time left unknown.

The row shows elapsed ÷ (elapsed + time left) as a percentage bar, with elapsed and time left on the right; while the time left is unknown, a wave and `elapsed, no estimate yet`. The percentage never decreases.

### D4. Item list

Below the bars, one line per document in flight, in the order they were queued: a spinner; a clock since the document was queued for extraction (or for its first stage when it needs none); the title, truncated to the terminal width and italic; its pages; its stages: `extracting` (or `queued` before MinerU parses it), then `extracted ✓, enriching 10/30`, then `…, embedding 5/100`, each stage reaching ✓. A finished document's spinner becomes ✓ and its clock stops; its line fades through darker greys over about a second and is removed, and the lines below move up. A failed document shows ✗ and its error stays in the result lines above. The list is capped at the terminal height minus the bars, ending with `+N more`.

Terminals do not reliably report their background colour, so the fade dims towards dark grey instead of the exact background; without 256 colours the line turns dim and is removed after the same time.

### D5. One document

A run with one document shows only its item line and the elapsed time: a page bar could only jump from nothing to everything.

### D6. Times

One duration format for every displayed time, the one `index status` uses: `12.3s`, `4m 05s`, `2h 03m`. The display redraws every 100 ms while some shown time is under a minute (tenths visible), otherwise every second. indicatif's own `{elapsed}` keys are not used.

### D7. Header tree

Indexes and embedding endpoints are printed as trees, one setting per line, so that no line wraps:

```
indexes
└─ main → laboro_main
   ├─ body      qwen3, context: title, headings
   └─ keywords  bm25 (english)
embeddings
└─ qwen3  qwen3-embedding:0.6b at localhost:11434, batch 32, 4 at a time
```

Long values are truncated to the terminal width on a terminal; piped output keeps them whole.

### D8. Other commands

- `index extract`: the extract bar, the overall row and the item list (stages: extraction only).
- `index rebuild`: as `sync`.
- `index eval`: a bar over queries with time left, the overall row, the item list of queries in flight with their profiles.
- `item enrich` and `item add`: a bar over identifiers looked up, the overall row, the identifiers in flight.
- Planning steps keep their spinner. Piped or redirected stderr keeps today's plain lines.

### D9. Styling

Titles italic (dim where italics are not supported); stage names in the stage colour; ✓ green, ✗ red; counts and times in the default colour. `NO_COLOR` disables colours and italics, as before.
