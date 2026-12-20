## MODIFIED Requirements

### Requirement: Enrichment SHALL describe each element once per target
Sync SHALL send each chunk outside bibliography and front matter to the `context` model, and each equation run, figure and table outside bibliography chunks to its kind's model, with a versioned prompt per kind whose context marks the element (`[Equation (4)]`) and gives it once; a `vision = true` model SHALL get a figure's image crop as a data URL. Answers SHALL be cached by target, model, prompt version, window and input (with image bytes), which the fingerprint covers.

#### Scenario: Model change of one target
- **WHEN** `[enrichment.figures]` moves to another model
- **THEN** only figure descriptions are requested again; context, equation and table descriptions come from the cache

#### Scenario: Figure image
- **WHEN** a figure with an image is enriched by a vision model
- **THEN** the request carries the image as a `data:image/...;base64,` URL

#### Scenario: One description, two uses
- **WHEN** an equation of chunk 4 is described
- **THEN** the equation point embeds it as its `description` part and chunk 4's vectors with `element_descriptions` embed it as a context line

#### Scenario: Element in its context
- **WHEN** Equation (4) is described
- **THEN** the prompt's context shows `[Equation (4)]` where the equation stands and its LaTeX appears only in the `<latex>` block
