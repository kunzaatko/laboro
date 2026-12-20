## ADDED Requirements

### Requirement: Image vectors SHALL respect an endpoint's image size limit
`[embeddings.NAME]` SHALL accept an optional positive `max_image_pixels`. An image whose width times height, read from its JPEG or PNG header, exceeds it SHALL get no image vector from that endpoint, and the run SHALL note the attachment and element. The element's other vectors SHALL be unaffected. The limit SHALL be part of the definitions of the endpoint's image vectors, not of its embedding identity.

#### Scenario: Oversized figure
- **WHEN** `max_image_pixels = 50_000_000` and a figure's image has 57,392,433 pixels
- **THEN** the figure gets no image vector, the run notes it, and the attachment is indexed

#### Scenario: Limit changed
- **WHEN** `max_image_pixels` changes
- **THEN** the image vectors' indexes re-index, reusing cached embeddings
