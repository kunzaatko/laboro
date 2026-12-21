## Why

Dimmed text (labels in `index status`, keys in `item list`, notes, `≈`) is faint on a light
terminal background, and finished lines in the sync display fade towards dark grey, away from a
light background.

## What Changes

- Laboro asks the terminal for its background colour once (OSC 11, via `terminal-colorsaurus`),
  only when output is styled for a terminal; no answer counts as dark.
- On a light background, secondary text is 256-colour grey 242 instead of dimmed (plain without
  256 colours), and finished lines fade from that grey towards white.
- Dark backgrounds keep dimmed text and the current fade.

## Impact

- New dependency `terminal-colorsaurus` (MIT/Apache-2.0).
- Code: `src/theme.rs`; every dimmed style in `delivery` and `zotero::listing` goes through it.
