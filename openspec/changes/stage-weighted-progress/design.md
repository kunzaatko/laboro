## Decisions

### D1. A document's progress is its pages times its weighted stage completion

For each document in flight: progress = pages × Σ over stages (weight × fraction done), where the stages are extraction, enrichment, embedding and writing, and a stage the document skips (cached extraction, no enrichment) is complete. Fractions: enrichment requests, embedded texts and written points done over queued, already tracked per target; extraction as in D3. A finished document counts its full pages, as today. The overall bar shows the sum over documents.

### D2. Stage weights from the run

Each stage's weight is its share of the measured time per page in this run: time spent in the stage divided by pages processed there, summed over finished stages. Until a stage has finished on at least one document, its default is used: extraction 0.7, enrichment 0.1 when enabled, embedding 0.15, writing 0.05, normalised over the stages that run. Weights are recomputed on every refresh, so the bar may move backwards slightly when they change; it is clamped to never decrease.

### D3. Extraction progress without page events

The MinerU client only sees a task's status. While a task runs, its fraction is elapsed time ÷ (pages × seconds per page), capped at 0.9, where seconds per page is measured from the documents extracted so far in the run, falling back to 1 second per page. If MinerU's task status reports processed pages (checked against a running server during implementation), that is used instead and the cap does not apply. Queueing time at the server (status pending) is not counted.

### D4. Display

The extraction lane's document lines show `done/total pages`, marked `(est.)` while estimated. The time-left estimate uses the weighted progress. Non-terminal output (plain lines) is unchanged.

## Implementation notes

### MinerU task status has no page progress (D3)

MinerU was not running during implementation, so the check was made against the upstream source (`opendatalab/MinerU`, `master`, December 2026): `mineru/tasks/contracts.py` and `docs/en/usage/tasks.md`. `GET /v1/tasks/{task_id}` returns a `TaskDetailResponse` whose `progress` is `{completed, failed, total}` counted in **files**, not pages; a file's states are `waiting-file`, `pending` (input ready, waiting for parsing resources), `running` (parsing, exporting or saving), `completed`, `failed` and `canceled`. A completed file carries `parse.duration_ms`, measured by the server without upload or queue waits, but nothing reports pages while a file runs. The estimate of D3 is therefore used as designed, with its 0.9 cap.

The MinerU client calls back on every status poll that finds the file `running`, and the extraction lane forwards that as a `Progress::parsing` event. The estimate starts at the first such poll, so download, upload, `waiting-file` and `pending` time are not counted; the repeated events also redraw the bars once per poll interval while a long document runs, since the display refreshes on events. A document never seen `running` (finished between two polls) is not part of the seconds-per-page measurement.

### Details the design left open

- The progress arithmetic lives in `delivery::meter`, a synchronous struct that takes the `Instant` of every event; `delivery::output` only feeds it events and draws its view. `TargetWeight` gains `enrich` and `embed`, so the meter knows which stages a target skips.
- A stage "runs" when some target of the run goes through it; weights are normalised over those stages, so `extract` weighs extraction alone and `eval` (no stages) counts a query only when it finishes.
- Stage times per document: extraction from the first `running` poll to the result; enrichment and embedding from entering the stage until the document moves to a later one (repeated chunkings add their time, their pages count once); writing until the attachment is written. Until two stages are measured the weights keep the defaults' proportions: unmeasured stages keep their default share relative to the measured ones.
- Within enrichment, embedding and writing, the fraction is done over queued units; a stage the document has moved past with nothing queued (for example BM25-only vectors) is complete.
- The time left still takes the larger of the extraction lane's estimate and the overall one, now from the weighted counts. The overall rate counts only work done: the pages credited for skipped stages took no time, so they are left out of both the rate and the remaining work. Otherwise a run with cached documents would start with a large share done at zero elapsed time and an estimate near zero.
- The extraction bar counts the estimated pages in flight as well and, like the overall bar, never decreases.
