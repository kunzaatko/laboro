## ADDED Requirements

### Requirement: Image requests SHALL stay within the endpoint's pixel limit
`max_image_pixels` SHALL bound the summed pixels of the images in one embedding request: a batch SHALL close before the image that would take it over the limit, within `batch_size`. Image sizes SHALL be read from JPEG, PNG, WebP and GIF headers.

#### Scenario: Many figures under the limit each
- **WHEN** `max_image_pixels = 40_000_000` and 32 WebP figures of together 57,392,433 pixels are embedded
- **THEN** they are sent in requests of at most 40,000,000 pixels each, and the attachment is indexed
