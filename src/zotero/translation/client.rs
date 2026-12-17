//! HTTP client of the Zotero translation server (`POST /search`).
//!
//! One identifier per request, because the server answers only the first identifier of a body.
//! `501` means the server recognised nothing or no translator found metadata. Laboro never starts
//! the server (`design.md` D1). With a [`TranslationCache`], answers (found and not found) are
//! read from and written to disk (D10).

use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

use super::TranslatorConfig;
use super::cache::{Cached, TranslationCache};
use super::identifier::Identifier;
use super::pdf::{OA_RESOLVER_URL, PdfFinder};

#[derive(Debug, thiserror::Error)]
pub(crate) enum TranslatorError {
    /// The server found no metadata (`501`).
    #[error("the translation server found no metadata: {0}")]
    NotFound(String),
    #[error("the translation server at {url} is unreachable ({detail}); start it with `just services-up`")]
    Unreachable {
        url: String,
        detail: String,
    },
    #[error("the translation server did not answer within {0:?}")]
    Timeout(Duration),
    #[error("the translation server returned HTTP {status}: {body}")]
    Status {
        status: u16,
        body: String,
    },
    #[error("unexpected translation server response: {0}")]
    Protocol(String),
}

/// Longest server message kept in an error.
const BODY_CHARS: usize = 300;

pub(crate) struct TranslatorClient {
    http: reqwest::Client,
    base: Url,
    timeout: Duration,
    concurrency: usize,
    cache: Option<TranslationCache>,
    /// Open-access PDFs for the translated works (D11).
    pdfs: PdfFinder,
}

impl TranslatorClient {
    pub(crate) fn new(config: &TranslatorConfig) -> Result<Self, TranslatorError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| TranslatorError::Protocol(error.without_url().to_string()))?;
        let resolver = Url::parse(OA_RESOLVER_URL).map_err(|error| TranslatorError::Protocol(error.to_string()))?;
        let pdfs = PdfFinder::new(resolver).map_err(|error| TranslatorError::Protocol(error.to_string()))?;
        Ok(Self {
            http,
            base: config.base_url.clone(),
            timeout: config.timeout,
            concurrency: config.concurrency,
            cache: None,
            pdfs,
        })
    }

    /// Reads and stores answers (translations and open-access lookups) in `cache`.
    pub(crate) fn with_cache(mut self, cache: TranslationCache) -> Self {
        self.pdfs = self.pdfs.with_cache(cache.clone());
        self.cache = Some(cache);
        self
    }

    /// Asks `resolver` instead of Zotero's open-access resolver (tests).
    #[cfg(test)]
    pub(crate) fn with_pdf_resolver(mut self, resolver: Url) -> Self {
        let cache = self.cache.clone();
        let mut pdfs = PdfFinder::new(resolver).expect("PDF finder");
        if let Some(cache) = cache {
            pdfs = pdfs.with_cache(cache);
        }
        self.pdfs = pdfs;
        self
    }

    /// The open-access PDF finder.
    pub(crate) fn pdfs(&self) -> &PdfFinder {
        &self.pdfs
    }

    /// Lookups in flight (`[translator].concurrency`).
    pub(crate) fn concurrency(&self) -> usize {
        self.concurrency
    }

    /// Translates one identifier into the server's Zotero API JSON items: from the cache unless
    /// `refresh` is set or there is no valid entry, else from the server (and then cached).
    pub(crate) async fn search(&self, identifier: &Identifier, refresh: bool) -> Result<Vec<Value>, TranslatorError> {
        if let Some(cache) = &self.cache
            && !refresh
        {
            let (cache, key) = (cache.clone(), identifier.to_string());
            let cached = tokio::task::spawn_blocking(move || cache.get(&key, std::time::SystemTime::now()))
                .await
                .unwrap_or(None);
            match cached {
                Some(Cached::Found(items)) => return Ok(items),
                Some(Cached::NotFound(message)) => return Err(TranslatorError::NotFound(message)),
                None => {}
            }
        }
        let answer = self.fetch(identifier).await;
        let cacheable = match &answer {
            Ok(items) => Some(Cached::Found(items.clone())),
            Err(TranslatorError::NotFound(message)) => Some(Cached::NotFound(message.clone())),
            Err(_) => None,
        };
        if let (Some(cache), Some(cacheable)) = (&self.cache, cacheable) {
            let (cache, key, server) = (cache.clone(), identifier.to_string(), self.base.to_string());
            let stored =
                tokio::task::spawn_blocking(move || cache.put(&key, &server, &cacheable, std::time::SystemTime::now()))
                    .await;
            if let Ok(Err(error)) = stored {
                tracing::warn!(%error, "translation could not be cached");
            }
        }
        answer
    }

    /// Drops the cached answer for `identifier` once a write used it.
    pub(crate) async fn consumed(&self, identifier: &Identifier) {
        let Some(cache) = self.cache.clone() else {
            return;
        };
        let key = identifier.to_string();
        if let Ok(Err(error)) = tokio::task::spawn_blocking(move || cache.remove(&key)).await {
            tracing::warn!(%error, "a used translation could not be removed from the cache");
        }
    }

    async fn fetch(&self, identifier: &Identifier) -> Result<Vec<Value>, TranslatorError> {
        let url = self
            .base
            .join("search")
            .map_err(|error| TranslatorError::Protocol(format!("invalid translator URL: {error}")))?;
        let response = self
            .http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "text/plain")
            .body(identifier.value().to_owned())
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|error| self.transport_error(error))?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(|error| self.transport_error(error))?;
        match status {
            200 => {
                let items: Vec<Value> = serde_json::from_str(&body)
                    .map_err(|error| TranslatorError::Protocol(format!("not a JSON item array: {error}")))?;
                if items.is_empty() {
                    return Err(TranslatorError::NotFound("no items returned".to_owned()));
                }
                Ok(items)
            }
            501 => Err(TranslatorError::NotFound(excerpt(&body))),
            status => Err(TranslatorError::Status {
                status,
                body: excerpt(&body),
            }),
        }
    }

    fn transport_error(&self, error: reqwest::Error) -> TranslatorError {
        if error.is_timeout() {
            TranslatorError::Timeout(self.timeout)
        } else {
            TranslatorError::Unreachable {
                url: self.base.to_string(),
                detail: error.without_url().to_string(),
            }
        }
    }
}

fn excerpt(body: &str) -> String {
    let body = body.trim();
    match body.char_indices().nth(BODY_CHARS) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::translation::convert::tests::fixture;

    fn client(server: &httpmock::MockServer) -> TranslatorClient {
        TranslatorClient::new(&TranslatorConfig {
            base_url: server.base_url().parse().expect("mock URL"),
            timeout: Duration::from_secs(5),
            concurrency: 2,
        })
        .expect("client")
    }

    fn id(input: &str) -> Identifier {
        Identifier::parse(input).expect(input)
    }

    #[tokio::test]
    async fn sends_one_normalised_identifier_as_plain_text() {
        let server = httpmock::MockServer::start_async().await;
        let body = serde_json::to_string(&fixture("doi")).expect("serialises");
        let mock = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/search")
                    .header("content-type", "text/plain")
                    .body("10.2307/4486062");
                then.status(200).header("content-type", "application/json").body(body);
            })
            .await;
        let items = client(&server).search(&id("https://doi.org/10.2307/4486062"), false).await.expect("found");
        mock.assert_async().await;
        assert_eq!(items[0]["DOI"], "10.2307/4486062");
    }

    #[tokio::test]
    async fn a_501_is_not_found_and_other_statuses_are_errors() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).body("10.9999/missing");
                then.status(501).body("No items returned from any translator");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).body("30044970");
                then.status(500).body("boom");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).body("1706.03762");
                then.status(200).body("<html>");
            })
            .await;
        let client = client(&server);
        let missing = client.search(&id("10.9999/missing"), false).await.expect_err("missing");
        assert!(
            matches!(&missing, TranslatorError::NotFound(message) if message == "No items returned from any translator")
        );
        assert!(matches!(
            client.search(&id("30044970"), false).await,
            Err(TranslatorError::Status {
                status: 500,
                ..
            })
        ));
        assert!(matches!(client.search(&id("1706.03762"), false).await, Err(TranslatorError::Protocol(_))));
    }

    #[tokio::test]
    async fn an_unreachable_server_says_how_to_start_it() {
        let client = TranslatorClient::new(&TranslatorConfig {
            base_url: "http://127.0.0.1:9/".parse().expect("URL"),
            timeout: Duration::from_secs(2),
            concurrency: 1,
        })
        .expect("client");
        let error = client.search(&id("10.2307/4486062"), false).await.expect_err("nothing listens on port 9");
        assert!(error.to_string().contains("just services-up"), "{error}");
    }

    #[tokio::test]
    async fn cached_answers_make_no_request_until_refreshed() {
        let server = httpmock::MockServer::start_async().await;
        let body = serde_json::to_string(&fixture("doi")).expect("serialises");
        let found = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).body("10.2307/4486062");
                then.status(200).body(body);
            })
            .await;
        let missing = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).body("10.9999/missing");
                then.status(501).body("No items returned from any translator");
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let client = client(&server).with_cache(TranslationCache::new(dir.path()));
        let doi = id("10.2307/4486062");
        let first = client.search(&doi, false).await.expect("fetched");
        assert_eq!(client.search(&doi, false).await.expect("cached"), first);
        found.assert_calls_async(1).await;
        for _ in 0..2 {
            assert!(matches!(client.search(&id("10.9999/missing"), false).await, Err(TranslatorError::NotFound(_))));
        }
        missing.assert_calls_async(1).await;

        client.search(&doi, true).await.expect("refreshed");
        found.assert_calls_async(2).await;
        client.consumed(&doi).await;
        client.search(&doi, false).await.expect("fetched again");
        found.assert_calls_async(3).await;
    }

    #[tokio::test]
    async fn failures_are_not_cached() {
        let server = httpmock::MockServer::start_async().await;
        let failing = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST);
                then.status(500).body("boom");
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let client = client(&server).with_cache(TranslationCache::new(dir.path()));
        for _ in 0..2 {
            assert!(client.search(&id("30044970"), false).await.is_err());
        }
        failing.assert_calls_async(2).await;
    }

    /// Runs against a real server: `TRANSLATOR_URL=http://127.0.0.1:1969 cargo nextest run live_translator`.
    #[tokio::test]
    async fn live_translator_answers_public_identifiers() {
        let Ok(url) = std::env::var("TRANSLATOR_URL") else {
            eprintln!("TRANSLATOR_URL is unset; skipping the live translator test");
            return;
        };
        let client = TranslatorClient::new(&TranslatorConfig {
            base_url: url.parse().expect("TRANSLATOR_URL is a URL"),
            timeout: Duration::from_secs(60),
            concurrency: 1,
        })
        .expect("client");
        let items = client.search(&id("10.2307/4486062"), false).await.expect("DOI found");
        assert_eq!(items[0]["itemType"], "journalArticle");
        let arxiv = client.search(&id("arXiv:1706.03762"), false).await.expect("arXiv found");
        assert!(arxiv.iter().any(|item| item["itemType"] == "note"), "arXiv comment note");
        assert!(matches!(
            client.search(&id("10.9999/laboro-does-not-exist"), false).await,
            Err(TranslatorError::NotFound(_))
        ));
    }
}
