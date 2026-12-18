## Decisions

### D1. A document's progress is its pages times its weighted stage completion

For each document in flight: progress = pages × Σ over stages (weight × fraction done), where the stages are extraction, enrichment, embedding and writing, and a stage the document skips (cached extraction, no enrichment) is complete. Fractions: enrichment requests, embedded texts and written points done over queued, already tracked per target; extraction as in D3. A finished document counts its full pages, as today. The overall bar shows the sum over documents.

### D2. Stage weights from the run, nothing assumed

Each stage's weight is its share of the measured time per page in this run: time spent in the stage divided by pages processed there, over the documents that completed it. There are no default weights: a document in flight counts only once every stage it goes through has been measured on some document; until then only finished documents count. Weights are recomputed on every refresh, so the raw sum may move backwards when they change; the bar is clamped to never decrease.

*Revised after review:* the first implementation started from benchmark-based default weights (extraction 0.7, enrichment 0.1, embedding 0.15, writing 0.05); the user rejected estimates that are not measured in the run.

### D3. Extraction counts when MinerU returns

MinerU's task status reports no page progress (see the implementation notes), so a document's extraction counts when its result arrives; there is no time-based interpolation. The client still reports when MinerU starts parsing a file, so the display can show how long it has been parsing and the run can measure extraction time without the queue.

*Revised after review:* the first implementation interpolated a running extraction from elapsed time and seconds per page (1 s per page until measured), capped at 90%; dropped for the same reason as D2.

### D4. Display

- **One document in the run:** no page bars, since its pages could only jump from 0 to all at its end. A spinner names its step and how long it has run, e.g. `Thesis (~300 p): parsing in MinerU for 1m 12s`, `waiting for MinerU`, `embedding 20/80`.
- **Several documents:** the overall bar and the stage bars. Extraction lane entries show `Thesis (~300 p) parsing 1m 12s`, or `queued` before MinerU starts. Until some work has completed (the first extraction, or the first finished document) the time left reads `no estimate until a document completes`.
- Non-terminal output (plain lines) and JSON are unchanged.

## Implementation notes

### MinerU task status has no page progress (D3)

MinerU was not running during implementation, so the check was made against the upstream source (`opendatalab/MinerU`, `master`, December 2026): `mineru/tasks/contracts.py` and `docs/en/usage/tasks.md`. `GET /v1/tasks/{task_id}` returns a `TaskDetailResponse` whose `progress` is `{completed, failed, total}` counted in **files**, not pages; a file's states are `waiting-file`, `pending` (input ready, waiting for parsing resources), `running` (parsing, exporting or saving), `completed`, `failed` and `canceled`. A completed file carries `parse.duration_ms`, measured by the server without upload or queue waits, but nothing reports pages while a file runs. Extraction therefore counts when the result arrives (D3).

The MinerU client calls back on every status poll that finds the file `running`, and the extraction lane forwards that as a `Progress::parsing` event. Parsing time starts at the first such poll, so download, upload, `waiting-file` and `pending` time are not counted; the repeated events also redraw the display once per poll interval while a long document runs, since it refreshes on events. A document never seen `running` (finished between two polls) is not part of the extraction measurement.

### Details the design left open

- The progress arithmetic lives in `delivery::meter`, a synchronous struct that takes the `Instant` of every event; `delivery::output` only feeds it events and draws its view. `TargetWeight` gains `enrich` and `embed`, so the meter knows which stages a target skips.
- A stage "runs" when some target of the run goes through it; weights are normalised over those stages, so `extract` weighs extraction alone and `eval` (no stages) counts a query only when it finishes.
- Stage times per document: extraction from the first `running` poll to the result; enrichment and embedding from entering the stage until the document moves to a later one (repeated chunkings add their time, their pages count once); writing until the attachment is written.
- Within enrichment, embedding and writing, the fraction is done over queued units; a stage the document has moved past with nothing queued (for example BM25-only vectors) is complete.
- The time left still takes the larger of the extraction lane's estimate and the overall one, now from the weighted counts. The overall rate counts only work done: the pages credited for skipped stages took no time, so they are left out of both the rate and the remaining work. Otherwise a run with cached documents would start with a large share done at zero elapsed time and an estimate near zero.
