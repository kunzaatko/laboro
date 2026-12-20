## ADDED Requirements

### Requirement: Every run SHALL reach an overall estimate
Every path through a run SHALL lead to an overall estimate. A stage whose units have all come from the caches, with no request sent, SHALL be taken to need no time for its remaining units until a request is measured. An embedding endpoint with no measured request SHALL use the embedding stage's mean time per chunk. An attachment parsing for longer than its pages measure SHALL count as due now rather than remove the extraction estimate. Finished and failed attachments SHALL leave the estimate.

#### Scenario: Enrichment from the caches
- **WHEN** the first document's enrichment came entirely from the cache and the second is not enriched yet
- **THEN** the overall row shows an estimate once the first is embedded

#### Scenario: Failed endpoint
- **WHEN** an attachment's first request to an endpoint fails and other attachments still need that endpoint
- **THEN** the estimate uses the embedding stage's mean time per chunk for it
