//! Semantic indexing capability.
//!
//! [`extract`] resolves Zotero targets and extracts PDFs through a MinerU API server
//! ([`mineru`]) into the result-ZIP [`cache`]. [`sync`] turns the cached results into
//! chunks ([`mineru::chunker`]), the vectors of each configured index ([`profiles`]: dense ones from
//! [`embedding`] through the [`embedding_cache`], BM25 ones computed by Qdrant) and Qdrant points
//! ([`index`], [`qdrant`]). Qdrant payloads are the only index state. [`search`] runs retrieval
//! profiles, restricted by a checked [`filter`], optionally reranked by [`rerank`]. Extract and sync run their targets
//! through the concurrent [`pipeline`] and report what they are doing, weighted by [`pages`],
//! through the display-only [`progress`] hook.
//!
//! Semantic code depends only on the curated [`crate::zotero`] capability
//! surface, never on generated SDK types or raw transports.

pub(crate) mod cache;
pub(crate) mod docs;
pub(crate) mod embedding;
pub(crate) mod embedding_cache;
pub(crate) mod enrich;
pub(crate) mod eval;
pub(crate) mod extract;
pub(crate) mod filter;
pub(crate) mod index;
pub(crate) mod links;
pub(crate) mod lock;
pub(crate) mod mineru;
pub(crate) mod pages;
pub(crate) mod payload;
pub(crate) mod pipeline;
#[cfg(test)]
mod pipeline_snapshots;
pub(crate) mod profiles;
pub(crate) mod progress;
pub(crate) mod qdrant;
pub(crate) mod rerank;
pub(crate) mod resource_uri;
pub(crate) mod search;
pub(crate) mod sync;
pub(crate) mod tags;
pub(crate) mod usage;
pub(crate) mod usage_log;
