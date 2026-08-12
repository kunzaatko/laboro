#![expect(dead_code, reason = "Stub for later implementation")]

//! Chunk identity derivation and chunker implementations.
//!
//! Chunk identities must be deterministic; Qdrant point IDs are derived from
//! them. This module must not depend on OCR, Qdrant, or Zotero internals.

use std::hash::{DefaultHasher, Hash, Hasher};

/// Placeholder chunk identity derived from a source label and content hash.
#[derive(Debug)]
pub(crate) struct ChunkId(pub(crate) u64);

impl ChunkId {
    /// Derive a deterministic chunk identity from normalized content.
    pub(crate) fn from_content(source: &str, content: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        content.hash(&mut hasher);
        Self(hasher.finish())
    }
}
