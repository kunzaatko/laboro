#![expect(dead_code, reason = "Stub for later implementation")]

//! MinerU OCR integration and canonical output model.
//!
//! Normalizes sync and async MinerU transport flows to the same domain output.
//! Must not depend on Qdrant, MCP, or chunking internals.

/// Canonical result of OCR processing used by downstream services.
#[derive(Debug)]
pub(crate) struct OcrOutput {
    /// Markdown representation of the extracted document.
    pub(crate) markdown: String,
}

impl OcrOutput {
    /// Create a placeholder OCR output for skeleton compilation.
    pub(crate) fn empty() -> Self {
        Self {
            markdown: String::new(),
        }
    }
}
