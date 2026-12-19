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

One duration format for every displayed time, the one `index status` uses: `12.3s`, `4m 05s`, `2h 03m`. The display redraws every 100 ms, whatever the shown times (*revised after review:* first every second once all times reached a minute, which the user found not fluid). indicatif's own `{elapsed}` keys are not used.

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

## Implementation notes

### MinerU reports no page progress (D1)

Checked against the upstream source (`opendatalab/MinerU`, `mineru/tasks/contracts.py` and `docs/en/usage/tasks.md`): `GET /v1/tasks/{task_id}` reports `progress` as `{completed, failed, total}` in files, not pages, and a file's states are `waiting-file`, `pending`, `running`, `completed`, `failed` and `canceled`. The MinerU client calls back on every poll that finds the file `running`; the first such poll starts the document's extraction time (`Progress::parsing`), so download, upload and queue time are not counted. A document never seen `running` (finished between two polls) counts as extracted but is not part of the seconds-per-page measurement.

### Events

- `Progress::working(id, lane, units)` is sent once a request holds its slot of the service's limit: in `Enricher::complete` after the semaphore permit, and in `EmbeddingClient::embed_batch` after its permit (the embedding progress callback now carries `Batch::{Cached, Sent, Embedded}`). `Progress::advance` follows on the answer. Retries inside the slot count as work.
- `Progress::reused(id, lane, units)` reports units answered from the enrichment or embedding cache. They count as done and as units in no time, so a stage's mean is its working time over all units done (cache hits included); it is known only once some unit was worked, so a stage answered only from caches so far has no estimate.
- A target's requests overlap, so `working` and `advance` are paired per target and lane in first-in, first-out order. The pairing can differ from the real one, but the sum of the working times of answered requests is the same in any pairing.
- `Progress::finished` gains `ok`, which picks ✓ or ✗; a failed target's unfinished units leave the queues.
- `Lane::Write` and `TargetWeight::write` are gone: writing has no bar (D2); `Stage::Write` remains and shows as `writing` on the item line.

### Estimates (D2, D3)

- Embedding is measured per endpoint (`[embeddings.NAME]`): sync names the endpoint before it queues a vector's chunks (`Progress::embedding`), and each endpoint keeps its own mean time per chunk and units per page, divided by its own `concurrency`; the embedding time left and its part of the pipeline rule are the sums over the endpoints. Until an endpoint has been seen, embedding is judged by the documents alone. (*Revised after review:* first one divisor, the smallest concurrency, for all endpoints.)
- Units per page for the pipeline rule come from the documents that reached writing, whose stage totals are final (an index with several chunkings or vectors queues in several steps). With enrichment or embedding in the run, the overall time left is therefore unknown until the first document has been written.
- "The enrichment of the last extracted document" is the mean pages of the documents not yet in the stage times the units per page at the stage's rate, divided by the concurrency (at most the document's units).
- Targets without stages (`eval` queries, identifiers to look up) form their own bar, timed from `started` to `finished`; `eval` runs queries one at a time, lookups `[translator].concurrency` at once.
- A stage bar shows a wave while it has completed nothing, its queue is empty or its time is unknown; its time left is shown only while it has units left.

### Display (D4–D7, D9)

- All lines, bars and waves are rendered as text by `delivery::output` from the meter's view and shown through one `{msg}` bar per line (the planning spinner keeps an indicatif spinner with a `{clock}` key formatted by `format::duration`). The item list is a pool of line bars below the overall row rather than a bar bound to each item: the lines below a removed item move up by being redrawn.
- A ticker thread redraws every 100 ms; events redraw at most every 50 ms. Spinners advance once per tick.
- A finished line holds for 300 ms, then fades over a second from grey 252 to 236 of the 256-colour ramp (detected from `COLORTERM` or a `TERM` naming 256 colours), or turns dim without it; without colours it stays as it is until it is removed. Failed lines (✗) fade too; their error stays in the result line above.
- The list fits the terminal height (rows minus the bars minus one), with `+N more` as the last line; titles are cut first, then the whole line, to the terminal width.
- Italics cannot be detected, so titles are italic whenever colours are on (D9's dim fallback is not used); `NO_COLOR` shows them plain.
- The item line also shows the step between stages (`reading`, `chunking`, `writing`).
- One document (D5): an `elapsed` row and its item line.
- Header (D7): vectors read `qwen3, context: title, headings`, `bm25 (english)` or `qwen3, document: title, abstractNote`; endpoints show dimensions only when configured; concurrency reads `N at a time`. The fields this adds to `ConfigSummary` are not serialized, so `index status --json` is unchanged. `index status` prints the same trees; only the stderr header is cut to the terminal width.

### Other commands (D8)

`item add` and `item enrich` report each lookup through two new `Phase` values, `Looking { slot, identifier }` and `Looked { slot, found }`, emitted inside each lookup's future; the CLI maps the lookup phase onto the reporter (`lookup` bar, identifiers in flight) and the other phases onto the spinner, which returns once every lookup has finished. `item list` keeps its spinner.
