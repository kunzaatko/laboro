//! Metadata translation: add items by identifier and enrich existing items.
//!
//! The Zotero translation server (`zotero/translation-server`) runs Zotero's translators behind
//! `POST /search`: an identifier in, Zotero API JSON out. Laboro is only its HTTP client
//! ([`client`]); the server is operated separately (`just services-up`).
//!
//! - [`identifier`]: recognition and normalisation of DOIs, ISBNs, PMIDs and arXiv IDs, and the
//!   identifiers a library item carries (synchronous).
//! - [`convert`]: translated items to library item data, filtered by the Zotero schema
//!   (synchronous).
//! - [`merge`]: the enrichment plan, filling empty fields and reporting conflicts (synchronous).
//! - [`cache`]: the on-disk cache of the server's answers, so a preview and the write after it
//!   ask the server once.
//! - [`operation`]: the two operations the MCP tools and the `laboro item` commands share; reads
//!   go local-first through the driver, writes through the web API.
//!
//! See `openspec/changes/metadata-translation/design.md` for the decisions (D1-D9).

pub(crate) mod cache;
pub(crate) mod client;
pub(crate) mod convert;
pub(crate) mod identifier;
pub(crate) mod merge;
pub(crate) mod operation;
pub(crate) mod pdf;
pub(crate) mod writer;

use std::time::Duration;

use reqwest::Url;

/// Resolved `[translator]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslatorConfig {
    pub(crate) base_url: Url,
    /// Per lookup.
    pub(crate) timeout: Duration,
    /// Lookups in flight.
    pub(crate) concurrency: usize,
}

/// Built-in `[translator]` defaults (`just services-up` publishes the server on this URL).
pub(crate) const DEFAULT_BASE_URL: &str = "http://127.0.0.1:1969";
pub(crate) const DEFAULT_TIMEOUT_SECONDS: u64 = 60;
pub(crate) const DEFAULT_CONCURRENCY: usize = 2;
