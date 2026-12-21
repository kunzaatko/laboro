## ADDED Requirements

### Requirement: URLs SHALL be terminal hyperlinks
On a terminal with colours, each `http://`, `https://` and `zotero://` URL a command prints SHALL be an OSC 8 hyperlink whose target and text are the URL, without trailing sentence punctuation. Output that is not styled SHALL contain no hyperlink sequences, and a line shortened to the terminal width SHALL keep its link's whole URL.

#### Scenario: A search hit on a terminal
- **WHEN** `laboro index search` prints a hit's `zotero://open-pdf/…` link to a terminal
- **THEN** the link opens that page in Zotero when clicked

#### Scenario: Piped output
- **WHEN** the same command's output is piped
- **THEN** the URL is plain text
