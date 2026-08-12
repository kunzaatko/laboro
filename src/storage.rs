#![expect(dead_code, reason = "Stub for later implementation")]

//! SQLite indexing-state ledger and schema versioning.
//!
//! Tracks what has been indexed, Zotero versions, and provenance. Must not
//! depend on OCR, Qdrant, or MCP internals.

use std::path::Path;

use anyhow::Context;

/// Placeholder ledger handle.
pub(crate) struct Ledger;

impl Ledger {
    /// Open or initialize the SQLite ledger at the given path.
    pub(crate) fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let _path = path.as_ref();
        rusqlite::Connection::open(_path).context("failed to open SQLite ledger")?;
        Ok(Self)
    }
}
