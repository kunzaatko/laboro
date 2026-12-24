## MODIFIED Requirements

### Requirement: Image vectors SHALL respect an endpoint's image size limit
`[embeddings.NAME]` SHALL accept an optional positive `max_image_pixels` and an optional positive `max_image_bytes`. An image over either SHALL get no image vector from that endpoint, and the run SHALL note the attachment and element; its other vectors SHALL be unaffected. The limits SHALL be part of the definitions of the endpoint's image vectors, not of its embedding identity.

#### Scenario: Oversized figure
- **WHEN** `max_image_pixels = 50_000_000` and a figure's image has 57,392,433 pixels
- **THEN** the figure gets no image vector, the run notes it, and the attachment is indexed

#### Scenario: Figure file too large
- **WHEN** `max_image_bytes = 20_971_520` and a figure's image file has 24,569,277 bytes
- **THEN** the figure gets no image vector, the run notes it, and the attachment is indexed

#### Scenario: Limit changed
- **WHEN** `max_image_pixels` or `max_image_bytes` changes
- **THEN** the image vectors' indexes re-index, reusing cached embeddings

### Requirement: Image requests SHALL stay within the endpoint's pixel limit
`max_image_pixels` SHALL bound the summed pixels, and `max_image_bytes` the summed decoded bytes, of the images in one embedding request: a batch SHALL close before the image that would take it over either limit, within `batch_size`. Image sizes SHALL be read from JPEG, PNG, WebP and GIF headers.

#### Scenario: Many figures under the limit each
- **WHEN** `max_image_pixels = 40_000_000` and 32 WebP figures of together 57,392,433 pixels are embedded
- **THEN** they are sent in requests of at most 40,000,000 pixels each, and the attachment is indexed

#### Scenario: Many large figure files
- **WHEN** `max_image_bytes = 20_971_520` and figures of together 24,569,277 bytes are embedded
- **THEN** they are sent in requests of at most 20,971,520 image bytes each, and the attachment is indexed
