## ADDED Requirements

### Requirement: Styled output SHALL suit the terminal's background
When a stream is coloured for a terminal, Laboro SHALL ask the terminal for its background colour once and treat no answer as dark. On a light background, secondary text SHALL be a mid grey instead of dimmed (plain without 256 colours), and finished lines SHALL fade towards the background; on a dark one, secondary text SHALL stay dimmed.

#### Scenario: Light terminal
- **WHEN** `index status` runs in a terminal with a white background and 256 colours
- **THEN** its labels are 256-colour grey 242, not dimmed

#### Scenario: Piped output
- **WHEN** the output of `item list` is piped and stderr is not a terminal
- **THEN** the terminal is not asked and nothing is styled
