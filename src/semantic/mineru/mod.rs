//! MinerU 4.x API-server provider.
//!
//! Laboro never starts or supervises MinerU: it is an HTTP [`client`] of a
//! separately operated `mineru-api` server. The server's result ZIP is cached
//! unchanged ([`crate::semantic::cache`]); [`document`] parses its
//! `structured_content.json` and [`chunker`] turns that into chunks.

pub(crate) mod chunker;
pub(crate) mod client;
pub(crate) mod document;
pub(crate) mod legacy;
pub(crate) mod outline;
pub(crate) mod references;
mod table;
mod units;

use std::time::Duration;

use reqwest::Url;
use serde::Deserialize;

/// Quality tier requested from the server (`--tier` on the server side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MineruTier {
    Flash,
    Basic,
    #[default]
    Standard,
    Advanced,
}

impl MineruTier {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Flash => "flash",
            Self::Basic => "basic",
            Self::Standard => "standard",
            Self::Advanced => "advanced",
        }
    }
}

/// OCR strategy requested from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MineruOcrMode {
    #[default]
    Auto,
    Txt,
    Ocr,
}

impl MineruOcrMode {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Txt => "txt",
            Self::Ocr => "ocr",
        }
    }
}

/// How long MinerU may parse one document once it runs it: `per_page` for each of its pages, at
/// least `minimum`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParseTimeout {
    pub(crate) per_page: Duration,
    pub(crate) minimum: Duration,
}

impl ParseTimeout {
    pub(crate) fn for_pages(self, pages: u32) -> Duration {
        self.per_page.saturating_mul(pages).max(self.minimum)
    }
}

/// Resolved `[mineru]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MineruConfig {
    pub(crate) url: Url,
    pub(crate) api_key_env: Option<String>,
    pub(crate) tier: MineruTier,
    pub(crate) ocr_mode: MineruOcrMode,
    pub(crate) parse_timeout: ParseTimeout,
    pub(crate) poll_interval: Duration,
    /// MinerU tasks in flight (scheduling only; not a fingerprint input).
    pub(crate) concurrency: usize,
}
