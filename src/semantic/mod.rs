//! Semantic indexing capability.
//!
//! [`extract`] resolves Zotero targets and extracts PDFs through a MinerU API server
//! ([`mineru`]) into the result-ZIP [`cache`]. [`sync`] turns the cached results into
//! chunks ([`mineru::chunker`]), embeddings ([`embedding`]) and Qdrant points
//! ([`index`], [`qdrant`]). Qdrant payloads are the only index state. Both report what they
//! are doing through the display-only [`progress`] hook.
//!
//! Semantic code depends only on the curated [`crate::zotero`] capability
//! surface, never on generated SDK types or raw transports.

pub(crate) mod cache;
pub(crate) mod docs;
pub(crate) mod embedding;
pub(crate) mod enrich;
pub(crate) mod eval;
pub(crate) mod extract;
pub(crate) mod index;
pub(crate) mod lock;
pub(crate) mod mineru;
pub(crate) mod payload;
pub(crate) mod progress;
pub(crate) mod qdrant;
pub(crate) mod resource_uri;
pub(crate) mod search;
pub(crate) mod sync;
