//! Open-access PDFs for translated items (`design.md` D11).
//!
//! The translation server never returns attachments, so PDFs come from two public sources: Zotero's
//! open-access resolver (`POST https://services.zotero.org/oa/search` with `{"doi": ...}`, the
//! service Zotero's own "Find Available PDF" uses; it answers with `{url?, pageURL, version}`
//! entries, and only those with a `url` are candidates) and arXiv (`https://arxiv.org/pdf/<id>`, a
//! submitted version). Candidates are tried in the order published, accepted, submitted, and a
//! download counts only when its body starts with `%PDF-`: publisher pages, login walls and bot
//! challenges answer with HTML. Resolver answers are cached like translations (key `oa:<doi>`).
//! Candidate ordering, PDF sniffing and file naming are synchronous; the client does the I/O.

use std::time::Duration;

use reqwest::Url;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use super::cache::{Cached, TranslationCache};
use super::identifier::Identifier;

/// Zotero's open-access resolver.
pub(crate) const OA_RESOLVER_URL: &str = "https://services.zotero.org/oa/search";
/// Largest PDF downloaded.
pub(crate) const MAX_PDF_BYTES: u64 = 200 * 1024 * 1024;
/// Per resolver request.
const RESOLVER_TIMEOUT: Duration = Duration::from_secs(30);
/// Per PDF download.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Longest file name stem built from a title.
const STEM_CHARS: usize = 100;

/// Which version of the work a PDF is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PdfVersion {
    Published,
    Accepted,
    Submitted,
}

impl PdfVersion {
    fn from_resolver(version: &str) -> Option<Self> {
        match version {
            "publishedVersion" => Some(Self::Published),
            "acceptedVersion" => Some(Self::Accepted),
            "submittedVersion" => Some(Self::Submitted),
            _ => None,
        }
    }

    /// The attachment title Zotero gives such a PDF.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Published => "Published Version",
            Self::Accepted => "Accepted Version",
            Self::Submitted => "Submitted Version",
        }
    }
}

/// A URL that may serve the work's PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) url: String,
    pub(crate) version: PdfVersion,
}

/// The DOI and arXiv ID a PDF can be found by, from identifiers of one work.
pub(crate) fn sources(identifiers: &[Identifier]) -> (Option<String>, Option<String>) {
    let mut doi = None;
    let mut arxiv = None;
    for identifier in identifiers {
        match (identifier, identifier.canonical()) {
            // A DataCite arXiv DOI (10.48550/arXiv.X) is the arXiv ID, not a DOI to resolve.
            (Identifier::Doi(value), Identifier::Doi(_)) if doi.is_none() => doi = Some(value.clone()),
            (_, Identifier::Arxiv(value)) if arxiv.is_none() => arxiv = Some(value),
            _ => {}
        }
    }
    (doi, arxiv)
}

/// Candidates from the resolver's answer and the arXiv ID, best first, without repeated URLs.
pub(crate) fn candidates(resolver: &[Value], arxiv: Option<&str>) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = resolver
        .iter()
        .filter_map(|entry| {
            let url = entry.get("url").and_then(Value::as_str).filter(|url| url.starts_with("http"))?;
            let version = PdfVersion::from_resolver(entry.get("version").and_then(Value::as_str)?)?;
            Some(Candidate {
                url: url.to_owned(),
                version,
            })
        })
        .collect();
    if let Some(id) = arxiv {
        found.push(Candidate {
            url: format!("https://arxiv.org/pdf/{id}"),
            version: PdfVersion::Submitted,
        });
    }
    // A stable sort keeps the resolver's order within a version.
    found.sort_by_key(|candidate| candidate.version);
    let mut unique: Vec<Candidate> = Vec::with_capacity(found.len());
    for candidate in found {
        if !unique.iter().any(|known| known.url == candidate.url) {
            unique.push(candidate);
        }
    }
    unique
}

/// Whether a body is a PDF.
pub(crate) fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}

/// The attachment file name: the item title, else the URL's last segment, made safe.
pub(crate) fn file_name(title: Option<&str>, url: &str) -> String {
    let from_url = Url::parse(url)
        .ok()
        .and_then(|url| url.path_segments()?.rev().find(|segment| !segment.is_empty()).map(str::to_owned));
    let raw = title.filter(|title| !title.trim().is_empty()).map(str::to_owned).or(from_url).unwrap_or_default();
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut stem: String = words.join(" ").chars().take(STEM_CHARS).collect();
    if stem.to_ascii_lowercase().ends_with(".pdf") {
        stem.truncate(stem.len() - 4);
    }
    let stem = stem.trim().trim_matches('.').trim();
    if stem.is_empty() {
        "document.pdf".to_owned()
    } else {
        format!("{stem}.pdf")
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PdfError {
    #[error("the open-access resolver is unreachable ({0})")]
    Unreachable(String),
    #[error("the open-access resolver returned HTTP {0}")]
    Status(u16),
    #[error("unexpected open-access resolver response: {0}")]
    Protocol(String),
}

/// Client of the open-access resolver and of the PDF hosts.
pub(crate) struct PdfFinder {
    http: reqwest::Client,
    resolver: Url,
    cache: Option<TranslationCache>,
}

impl PdfFinder {
    pub(crate) fn new(resolver: Url) -> Result<Self, PdfError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Laboro/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| PdfError::Protocol(error.without_url().to_string()))?;
        Ok(Self {
            http,
            resolver,
            cache: None,
        })
    }

    pub(crate) fn with_cache(mut self, cache: TranslationCache) -> Self {
        self.cache = Some(cache);
        self
    }

    fn cache_key(doi: &str) -> String {
        format!("oa:doi:{doi}")
    }

    /// The resolver's entries for `doi`: from the cache unless `refresh` is set, else asked (and
    /// cached).
    pub(crate) async fn resolve(&self, doi: &str, refresh: bool) -> Result<Vec<Value>, PdfError> {
        let key = Self::cache_key(doi);
        if let Some(cache) = &self.cache
            && !refresh
        {
            let (cache, key) = (cache.clone(), key.clone());
            let cached = tokio::task::spawn_blocking(move || cache.get(&key, std::time::SystemTime::now()))
                .await
                .unwrap_or(None);
            if let Some(Cached::Found(entries)) = cached {
                return Ok(entries);
            }
        }
        let response = self
            .http
            .post(self.resolver.clone())
            .json(&serde_json::json!({ "doi": doi }))
            .timeout(RESOLVER_TIMEOUT)
            .send()
            .await
            .map_err(|error| PdfError::Unreachable(error.without_url().to_string()))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(PdfError::Status(status));
        }
        let entries: Vec<Value> =
            response.json().await.map_err(|error| PdfError::Protocol(error.without_url().to_string()))?;
        if let Some(cache) = self.cache.clone() {
            let (server, answer) = (self.resolver.to_string(), Cached::Found(entries.clone()));
            let stored =
                tokio::task::spawn_blocking(move || cache.put(&key, &server, &answer, std::time::SystemTime::now()))
                    .await;
            if let Ok(Err(error)) = stored {
                tracing::warn!(%error, "an open-access lookup could not be cached");
            }
        }
        Ok(entries)
    }

    /// Drops the cached resolver answer for `doi` once its PDF was attached.
    pub(crate) async fn consumed(&self, doi: &str) {
        let Some(cache) = self.cache.clone() else {
            return;
        };
        let key = Self::cache_key(doi);
        if let Ok(Err(error)) = tokio::task::spawn_blocking(move || cache.remove(&key)).await {
            tracing::warn!(%error, "a used open-access lookup could not be removed from the cache");
        }
    }

    /// Downloads `url` (following redirects) when it is a PDF of at most [`MAX_PDF_BYTES`]; the
    /// error says why it is not.
    pub(crate) async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut response = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, "application/pdf,*/*;q=0.5")
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    "timed out".to_owned()
                } else {
                    "unreachable".to_owned()
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        if response.content_length().is_some_and(|length| length > MAX_PDF_BYTES) {
            return Err(format!("larger than {} MB", MAX_PDF_BYTES / (1024 * 1024)));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("no content type")
            .to_owned();
        let mut body = Vec::new();
        loop {
            let chunk = response.chunk().await.map_err(|error| {
                if error.is_timeout() {
                    "timed out".to_owned()
                } else {
                    "download failed".to_owned()
                }
            })?;
            let Some(chunk) = chunk else {
                break;
            };
            body.extend_from_slice(&chunk);
            if body.len() as u64 > MAX_PDF_BYTES {
                return Err(format!("larger than {} MB", MAX_PDF_BYTES / (1024 * 1024)));
            }
            if body.len() >= 5 && !is_pdf(&body) {
                return Err(format!("not a PDF ({content_type})"));
            }
        }
        if is_pdf(&body) {
            Ok(body)
        } else {
            Err(format!("not a PDF ({content_type})"))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn resolver_fixture(name: &str) -> Vec<Value> {
        let text = match name {
            "pone" => include_str!("fixtures/oa-10.1371-journal.pone.0000308.json"),
            "celrep" => include_str!("fixtures/oa-10.1016-j.celrep.2018.06.105.json"),
            other => panic!("no resolver fixture {other}"),
        };
        serde_json::from_str(text).expect("fixture is JSON")
    }

    fn id(input: &str) -> Identifier {
        Identifier::parse(input).expect(input)
    }

    #[test]
    fn candidates_are_ordered_published_accepted_submitted() {
        let celrep = candidates(&resolver_fixture("celrep"), None);
        assert_eq!(
            celrep,
            vec![
                Candidate {
                    url: "https://www.cell.com/article/S2211124718310477/pdf".into(),
                    version: PdfVersion::Published,
                },
                Candidate {
                    url: "https://www.biorxiv.org/content/biorxiv/early/2018/04/16/190603.full.pdf".into(),
                    version: PdfVersion::Submitted,
                },
            ],
            "entries without a url (landing pages) are not candidates"
        );
        let pone = candidates(&resolver_fixture("pone"), None);
        assert_eq!(pone.len(), 1);
        assert_eq!(pone[0].url, "https://pmc.ncbi.nlm.nih.gov/articles/PMC1817752/pdf/");

        let mixed = candidates(
            &[
                json!({"url": "https://repo.example/sub.pdf", "version": "submittedVersion"}),
                json!({"url": "https://repo.example/acc.pdf", "version": "acceptedVersion"}),
                json!({"url": "https://repo.example/acc.pdf", "version": "acceptedVersion"}),
                json!({"url": "ftp://old.example/x.pdf", "version": "publishedVersion"}),
                json!({"url": "https://repo.example/odd.pdf", "version": "draft"}),
            ],
            Some("1706.03762"),
        );
        let urls: Vec<&str> = mixed.iter().map(|candidate| candidate.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://repo.example/acc.pdf", "https://repo.example/sub.pdf", "https://arxiv.org/pdf/1706.03762"]
        );
        assert!(candidates(&[], None).is_empty());
    }

    #[test]
    fn sources_take_the_first_doi_and_the_arxiv_id() {
        assert_eq!(
            sources(&[id("pmid:30044970"), id("10.1016/j.celrep.2018.06.105"), id("10.1/second")]),
            (Some("10.1016/j.celrep.2018.06.105".to_owned()), None)
        );
        assert_eq!(sources(&[id("10.48550/arXiv.1706.03762")]), (None, Some("1706.03762".to_owned())));
        assert_eq!(sources(&[id("9780262033848")]), (None, None));
    }

    #[test]
    fn only_bodies_starting_with_the_pdf_magic_are_pdfs() {
        assert!(is_pdf(b"%PDF-1.7\n..."));
        assert!(!is_pdf(b"\n\n\n\n<html>"));
        assert!(!is_pdf(b"<!DOCTYPE html>"));
        assert!(!is_pdf(b"%PD"));
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(
            file_name(Some("Attention Is All You Need"), "https://arxiv.org/pdf/1706.03762"),
            "Attention Is All You Need.pdf"
        );
        assert_eq!(file_name(Some("A/B: \"quoted\"?\n"), "https://x.example/a.pdf"), "A B quoted.pdf");
        assert_eq!(file_name(None, "https://x.example/files/paper.pdf?download=1"), "paper.pdf");
        assert_eq!(file_name(Some("  "), "https://x.example/"), "document.pdf");
        assert_eq!(file_name(Some(&"x".repeat(300)), "u").len(), STEM_CHARS + 4);
    }

    #[tokio::test]
    async fn resolver_answers_are_cached_until_refreshed_or_consumed() {
        let server = httpmock::MockServer::start_async().await;
        let resolver = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/oa/search")
                    .json_body(json!({"doi": "10.1016/j.celrep.2018.06.105"}));
                then.status(200).json_body(json!(resolver_fixture("celrep")));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let finder = PdfFinder::new(format!("{}/oa/search", server.base_url()).parse().expect("URL"))
            .expect("finder")
            .with_cache(TranslationCache::new(dir.path()));
        let doi = "10.1016/j.celrep.2018.06.105";
        let first = finder.resolve(doi, false).await.expect("resolved");
        assert_eq!(finder.resolve(doi, false).await.expect("cached"), first);
        resolver.assert_calls_async(1).await;
        finder.resolve(doi, true).await.expect("refreshed");
        resolver.assert_calls_async(2).await;
        finder.consumed(doi).await;
        finder.resolve(doi, false).await.expect("asked again");
        resolver.assert_calls_async(3).await;
    }

    #[tokio::test]
    async fn downloads_accept_pdfs_only() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.path("/paper.pdf");
                then.status(200).header("content-type", "application/pdf").body("%PDF-1.5\nbody");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.path("/challenge");
                then.status(200).header("content-type", "text/html").body("\n\n<html>proof of work</html>");
            })
            .await;
        server
            .mock_async(|when, then| {
                when.path("/forbidden");
                then.status(403).body("<!DOCTYPE html>");
            })
            .await;
        let finder = PdfFinder::new(server.url("/oa/search").parse().expect("URL")).expect("finder");
        assert_eq!(finder.download(&server.url("/paper.pdf")).await.expect("pdf"), b"%PDF-1.5\nbody");
        assert_eq!(finder.download(&server.url("/challenge")).await, Err("not a PDF (text/html)".to_owned()));
        assert_eq!(finder.download(&server.url("/forbidden")).await, Err("HTTP 403".to_owned()));
    }
}
