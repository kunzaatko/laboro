## Why

`index status` showed an image vector as `0 tokens` next to its cost, because it counted only text
tokens, and a vector whose provider reported only a cost got no estimate.

## What Changes

- Status counts an image vector's image tokens as its tokens, labelled `image tokens`.
- A vector whose points record a cost but no tokens shows `tokens not reported`, and its estimate
  is the cost scaled by pages (or texts) without a token figure.
- An embedding response reporting 0 tokens counts as not reporting tokens.

## Impact

- Code: `src/delivery/status.rs`, `src/semantic/usage.rs`. JSON: `tokens` of an image vector now
  holds its image tokens, with `image: true`; an estimate's `tokens` may be null.
