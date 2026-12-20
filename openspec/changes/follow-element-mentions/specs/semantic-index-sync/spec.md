## ADDED Requirements

### Requirement: Enrichment windows SHALL end between blocks
The section text of a context or element prompt SHALL be cut between paragraphs and, inside the paragraph at its focus, between lines (table rows) or sentences; only a single line or sentence longer than the window SHALL be cut at words.

#### Scenario: Table larger than the window
- **WHEN** a 1,500-character window centres on a 2,000-character table
- **THEN** the window holds whole rows of it and no cut row

### Requirement: Element prompts SHALL give the text that mentions the element
An element's prompt SHALL mark the element and every other figure and table in its section text (`[Table 2]`), and SHALL add a `<mentions>` block with at most three windows of at most 400 characters around its in-text mentions (the mentioning sentence and the next), in document order, leaving out those the section text holds.

#### Scenario: Table discussed in its section
- **WHEN** Table 3 is placed in section 4.3, where Figure 6 also stands
- **THEN** its context is the prose of 4.3 with `[Table 3]` and `[Figure 6]` and no rows of another table

#### Scenario: Mention in another section
- **WHEN** Figure 2 stands in the introduction and section 3.1 says "Figure 2 shows the input events"
- **THEN** the prompt's `<mentions>` block holds that sentence
