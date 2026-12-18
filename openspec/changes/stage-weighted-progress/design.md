## Decisions

### D1. A document's progress is its pages times its weighted stage completion

For each document in flight: progress = pages × Σ over stages (weight × fraction done), where the stages are extraction, enrichment, embedding and writing, and a stage the document skips (cached extraction, no enrichment) is complete. Fractions: enrichment requests, embedded texts and written points done over queued, already tracked per target; extraction as in D3. A finished document counts its full pages, as today. The overall bar shows the sum over documents.

### D2. Stage weights from the run

Each stage's weight is its share of the measured time per page in this run: time spent in the stage divided by pages processed there, summed over finished stages. Until a stage has finished on at least one document, its default is used: extraction 0.7, enrichment 0.1 when enabled, embedding 0.15, writing 0.05, normalised over the stages that run. Weights are recomputed on every refresh, so the bar may move backwards slightly when they change; it is clamped to never decrease.

### D3. Extraction progress without page events

The MinerU client only sees a task's status. While a task runs, its fraction is elapsed time ÷ (pages × seconds per page), capped at 0.9, where seconds per page is measured from the documents extracted so far in the run, falling back to 1 second per page. If MinerU's task status reports processed pages (checked against a running server during implementation), that is used instead and the cap does not apply. Queueing time at the server (status pending) is not counted.

### D4. Display

The extraction lane's document lines show `done/total pages`, marked `(est.)` while estimated. The time-left estimate uses the weighted progress. Non-terminal output (plain lines) is unchanged.
