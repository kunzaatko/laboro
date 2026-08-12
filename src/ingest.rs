#![expect(dead_code, reason = "Stub for later implementation")]

//! Zotero item fetching and content source selection.
//!
//! Identifies attachments and resolves the preferred content source for indexing.
//! Must not know about OCR transport details or the selected chunking strategy.

/// Placeholder item key for the ingest boundary.
#[derive(Debug)]
pub(crate) struct ItemKey(pub(crate) String);
