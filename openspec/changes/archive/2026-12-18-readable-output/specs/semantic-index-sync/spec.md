## ADDED Requirements

### Requirement: Text output SHALL show numbers in readable units
The text output of every CLI command SHALL format numbers for reading: counts above 999 with a short-scale suffix rounded to one decimal below 100 of the unit (`1.3K`), byte sizes in IEC units (`19.5 MiB`), costs in US dollars with two decimals from $1 and two significant digits below, never in scientific notation (`$0.0016`), and percentages with at most one decimal. Values SHALL be rounded, not truncated. JSON output SHALL keep exact numbers.

#### Scenario: Token count
- **WHEN** a report shows 1,399 tokens
- **THEN** it reads `1.4K tokens`, and the JSON output holds `1399`

#### Scenario: Small cost
- **WHEN** a cost is 0.0000126 dollars
- **THEN** it reads `$0.000013`

### Requirement: Terminal output SHALL be styled
On a terminal, command output SHALL style section titles, labels and outcomes; without a terminal or with `NO_COLOR` set it SHALL be plain text with the same lines.

#### Scenario: Piped status
- **WHEN** `laboro index status | cat` runs
- **THEN** the output contains no escape sequences
