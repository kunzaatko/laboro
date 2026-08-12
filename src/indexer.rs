#![expect(dead_code, reason = "Stub for later implementation")]

//! Indexing pipeline orchestration.
//!
//! Coordinates ingest, OCR, chunking, state tracking, and upsert. Must not
//! depend on the MCP tool surface; callers include the CLI and future services.

/// Initial pipeline context placeholder.
#[derive(Debug)]
pub(crate) struct IndexPipeline;

impl IndexPipeline {
    /// Create a new pipeline instance.
    pub(crate) fn new() -> Self {
        Self
    }
}

impl Default for IndexPipeline {
    fn default() -> Self {
        Self::new()
    }
}
