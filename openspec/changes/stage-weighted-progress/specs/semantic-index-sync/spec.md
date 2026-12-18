## ADDED Requirements

### Requirement: Progress SHALL advance within a document
With several documents in a run, the overall bar SHALL count each document in flight as its pages times its completion across the stages, weighted by the time per page each stage has taken in the run, and SHALL never decrease.

#### Scenario: Embedding half done
- **WHEN** one document has finished every stage and another is extracted and half embedded
- **THEN** the second counts more than its extraction share and less than its full pages

### Requirement: Progress SHALL use only what the run measured
No stage weight or rate SHALL be assumed before the run measures it: a document in flight SHALL count only once every stage it goes through has been measured on some document, and a document's extraction SHALL count when MinerU returns its result. Until some work has completed, the display SHALL say that there is no time estimate yet.

#### Scenario: Nothing completed yet
- **WHEN** several documents are being parsed and none has been extracted
- **THEN** the display shows no pages done and says there is no time estimate until a document completes

### Requirement: One document SHALL show its step
With one document in a run, the terminal display SHALL show the document's current step and elapsed time instead of page bars.

#### Scenario: One long thesis
- **WHEN** a run indexes a single 300-page thesis that MinerU is parsing
- **THEN** the display shows no page bar but a spinner saying it is parsing in MinerU and for how long
