## ADDED Requirements

### Requirement: Progress SHALL advance within a document
The overall bar SHALL count each document in flight as its pages times its completion across the stages, weighted by the time per page each stage has taken in the run, and SHALL never decrease. While MinerU extracts a document, its extraction SHALL be estimated from the elapsed time and the measured time per page, below 90% until the result arrives, unless MinerU reports its progress.

#### Scenario: One long thesis
- **WHEN** a 300-page thesis has been extracting for half of its estimated time
- **THEN** the overall bar shows part of its pages done and the extraction lane marks the page count as estimated, instead of showing zero pages until the thesis finishes

#### Scenario: Embedding half done
- **WHEN** a document's extraction is done and half of its chunks are embedded
- **THEN** its pages count as more than the extraction share and less than complete
