## 1. Output limit

- [x] 1.1 `[models.NAME].max_output_tokens`, sent as `max_tokens`
- [x] 1.2 Drop answers that stop at the limit (`finish_reason = "length"`) or report as many output tokens; cache them, note them
- [x] 1.3 Test: a runaway answer is dropped, cached and not requested again; a cached longer answer is dropped

## 2. Input limit

- [x] 2.1 `[embeddings.NAME].max_input_tokens`
- [x] 2.2 Leave out element descriptions, then the context note, until a chunk text fits; note it
- [x] 2.3 Test the trimming order

## 3. Docs

- [x] 3.1 Configuration and chunking pages, sample config
