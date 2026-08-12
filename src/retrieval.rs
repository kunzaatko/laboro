#![expect(dead_code, reason = "Stub for later implementation")]

//! Qdrant collection contract and payload models.
//!
//! Defines the semantic retrieval surface. Must not depend on OCR internals or
//! Zotero CRUD logic.

/// Placeholder Qdrant point payload.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct PointPayload {
    /// Source chunk identity used for deterministic point IDs.
    pub(crate) chunk_id: String,
}
