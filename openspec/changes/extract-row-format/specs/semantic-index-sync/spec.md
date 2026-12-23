## ADDED Requirements

### Requirement: Extract rows SHALL use the sync columns
`index extract` plan and result rows SHALL show the change symbol, the action (`extract`, `cached`, `skip`, `unavailable`), the parent title, the attachment key and the detail: the source and size in a plan, the chunk count and time taken or the error in a result. A real run SHALL print only result rows and end with one summary, as `index sync` does.

#### Scenario: Extracting one paper
- **WHEN** `index extract` parses one 28-page paper into 76 chunks in 4.8 s
- **THEN** its row reads `+ extract`, the title, the attachment key, `76 chunks` and `(4.8s)`, and no plan row precedes it
