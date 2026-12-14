//! Semantic indexing capability.
//!
//! Currently the extraction stage only: [`extract`] resolves Zotero targets and
//! extracts PDFs through a MinerU API server ([`mineru`]) into the result-ZIP
//! [`cache`]. Embedding and vector sync arrive in later phases.
//!
//! Semantic code depends only on the curated [`crate::zotero`] capability
//! surface, never on generated SDK types or raw transports.

pub(crate) mod cache;
pub(crate) mod extract;
pub(crate) mod mineru;
// Consumed by the payload builder in a later phase.
#[allow(dead_code, reason = "no production consumer until points are built")]
pub(crate) mod payload;
