//! Reranking client for `[rerankers.NAME]`.
//!
//! The `cohere` adapter sends `POST {base_url}/rerank` with `{"model","query","documents","top_n"}`
//! and reads `{"results":[{"index","relevance_score"}]}`: the shape Cohere, Jina, Voyage, vLLM,
//! llama.cpp (`--reranking`), Infinity and OpenRouter accept. The `tei` adapter sends
//! `{"query","texts","truncate":true}` and reads a bare `[{"index","score"}]`: Text Embeddings
//! Inference, and llama.cpp when it is sent `texts`. Rate limits (429), server errors (5xx) and
//! connection failures are retried like embedding requests; at most `concurrency` requests are in
//! flight per reranker. The response's usage (search units or tokens) is returned with the ranking.

use std::time::Duration;

use reqwest::{StatusCode, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::retry::{MODEL_RETRY, RetryPolicy, Verdict, retry_after_header, retrying};
use crate::semantic::usage::{Kind, Prices, Reported, Tally};
use crate::text::safe_text;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// The request shape a reranking endpoint speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RerankApi {
    /// `POST {base_url}/rerank` with `{model, query, documents, top_n}`, answered with
    /// `{results: [{index, relevance_score}]}`.
    #[default]
    Cohere,
    /// `POST {base_url}/rerank` with `{query, texts, truncate}`, answered with `[{index, score}]`.
    Tei,
}

/// Resolved `[rerankers.NAME]` settings.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RerankerConfig {
    pub(crate) api: RerankApi,
    pub(crate) base_url: Url,
    pub(crate) model: String,
    pub(crate) api_key_env: Option<String>,
    /// Requests in flight.
    pub(crate) concurrency: usize,
    /// `price` (reporting only).
    pub(crate) prices: Prices,
    /// The default relevance threshold of the profiles reranking with it.
    pub(crate) min_relevance: Option<f32>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RerankError {
    #[error("rerank request failed: {0}")]
    Transport(String),
    #[error("reranker returned HTTP {status}: {body}")]
    Status {
        status: u16,
        body: String,
        /// The response's `Retry-After`.
        retry_after: Option<Duration>,
    },
    #[error("rerank response is invalid: {0}")]
    Response(String),
}

/// The `cohere` response.
#[derive(Deserialize)]
struct CohereResponse {
    results: Vec<CohereItem>,
}

#[derive(Deserialize)]
struct CohereItem {
    index: usize,
    relevance_score: f32,
}

/// One entry of the `tei` response, a bare array.
#[derive(Deserialize)]
struct TeiItem {
    index: usize,
    score: f32,
}

/// The `(index, score)` pairs of a response in the shape of `api`.
fn parse(api: RerankApi, value: serde_json::Value) -> Result<Vec<(usize, f32)>, serde_json::Error> {
    Ok(match api {
        RerankApi::Cohere => serde_json::from_value::<CohereResponse>(value)?
            .results
            .into_iter()
            .map(|item| (item.index, item.relevance_score))
            .collect(),
        RerankApi::Tei => {
            serde_json::from_value::<Vec<TeiItem>>(value)?.into_iter().map(|item| (item.index, item.score)).collect()
        }
    })
}

#[derive(Debug)]
pub(crate) struct RerankClient {
    http: reqwest::Client,
    endpoint: String,
    api: RerankApi,
    model: String,
    api_key: Option<SecretString>,
    retry: RetryPolicy,
    requests: Semaphore,
}

impl RerankClient {
    pub(crate) fn new(config: &RerankerConfig, api_key: Option<SecretString>) -> Result<Self, RerankError> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| RerankError::Transport(error.without_url().to_string()))?;
        Ok(Self {
            http,
            endpoint: format!("{}/rerank", config.base_url.as_str().trim_end_matches('/')),
            api: config.api,
            model: config.model.clone(),
            api_key,
            retry: MODEL_RETRY,
            requests: Semaphore::new(config.concurrency.max(1)),
        })
    }

    /// The `top_n` best documents for `query` as `(index into documents, score)`, best first, and
    /// what the request spent.
    pub(crate) async fn rerank(
        &self,
        query: &str,
        documents: &[String],
        top_n: usize,
    ) -> Result<(Vec<(usize, f32)>, Tally), RerankError> {
        if documents.is_empty() {
            return Ok((Vec::new(), Tally::default()));
        }
        let _slot = self
            .requests
            .acquire()
            .await
            .map_err(|error| RerankError::Transport(format!("request limit closed: {error}")))?;
        let body = match self.api {
            RerankApi::Cohere => json!({"model": self.model, "query": query, "documents": documents, "top_n": top_n}),
            RerankApi::Tei => json!({"query": query, "texts": documents, "truncate": true}),
        };
        let (response, reported) = retrying(&self.retry, || self.post(&body), verdict).await?;
        Ok((ranked(response, documents.len(), top_n)?, Tally::of(Kind::Rerank, &reported)))
    }

    async fn post(&self, body: &serde_json::Value) -> Result<(Vec<(usize, f32)>, Reported), RerankError> {
        let mut request = self.http.post(&self.endpoint).json(body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.expose_secret());
        }
        let response = request.send().await.map_err(|error| RerankError::Transport(error.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after_header(response.headers());
            let text = response.text().await.unwrap_or_default();
            return Err(RerankError::Status {
                status: status.as_u16(),
                body: safe_text(&text.chars().take(200).collect::<String>()),
                retry_after,
            });
        }
        let value: serde_json::Value =
            response.json().await.map_err(|error| RerankError::Response(error.without_url().to_string()))?;
        let reported = Reported::rerank(&value);
        let parsed = parse(self.api, value).map_err(|error| RerankError::Response(error.to_string()))?;
        Ok((parsed, reported))
    }
}

/// The results sorted by score, best first, checked for range and duplicates, at most `top_n`.
fn ranked(response: Vec<(usize, f32)>, documents: usize, top_n: usize) -> Result<Vec<(usize, f32)>, RerankError> {
    let mut seen = vec![false; documents];
    let mut results = Vec::with_capacity(response.len());
    for (index, score) in response {
        let slot = seen.get_mut(index).ok_or_else(|| RerankError::Response(format!("index {index} out of range")))?;
        if std::mem::replace(slot, true) {
            return Err(RerankError::Response(format!("duplicate index {index}")));
        }
        results.push((index, score));
    }
    results.sort_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(&right.0)));
    results.truncate(top_n);
    Ok(results)
}

fn verdict(error: &RerankError) -> Verdict {
    match error {
        RerankError::Transport(_) => Verdict::Retry(None),
        RerankError::Status {
            status,
            retry_after,
            ..
        } if *status == StatusCode::TOO_MANY_REQUESTS.as_u16() || *status >= 500 => Verdict::Retry(*retry_after),
        RerankError::Status {
            ..
        }
        | RerankError::Response(_) => Verdict::Final,
    }
}

impl RerankError {
    /// The reranker answered 429 (to the last of its retries).
    pub(crate) fn is_rate_limited(&self) -> bool {
        matches!(
            self,
            Self::Status {
                status: 429,
                ..
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use httpmock::prelude::*;

    use super::*;

    fn client(server: &MockServer, key: Option<&str>) -> RerankClient {
        client_for(RerankApi::Cohere, server, key)
    }

    fn client_for(api: RerankApi, server: &MockServer, key: Option<&str>) -> RerankClient {
        let config = RerankerConfig {
            api,
            base_url: server.url("/v1/").parse().expect("url"),
            model: "bge".into(),
            api_key_env: None,
            concurrency: 2,
            prices: Prices::default(),
            min_relevance: None,
        };
        let mut client = RerankClient::new(&config, key.map(|key| SecretString::from(key.to_owned()))).expect("client");
        client.retry = crate::retry::RetryPolicy {
            base_delay: Duration::from_millis(1),
            cap: Duration::from_millis(1),
            ..MODEL_RETRY
        };
        client
    }

    fn documents() -> Vec<String> {
        vec!["a".into(), "b".into(), "c".into()]
    }

    #[tokio::test]
    async fn sends_the_cohere_shape_and_orders_by_score() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/rerank")
                .header("authorization", "Bearer secret")
                .json_body(json!({"model": "bge", "query": "q", "documents": ["a", "b", "c"], "top_n": 2}));
            then.status(200).json_body(json!({"results": [
                {"index": 0, "relevance_score": 0.1}, {"index": 2, "relevance_score": 0.9}]}));
        });
        let (ranked, spent) = client(&server, Some("secret")).rerank("q", &documents(), 2).await.expect("reranks");
        assert_eq!(ranked, vec![(2, 0.9), (0, 0.1)]);
        assert_eq!(spent.priced.searches, 1, "one search when no units are reported");
        assert_eq!(spent.priced.unreported, 1);
        mock.assert();
    }

    #[tokio::test]
    async fn sends_the_tei_shape_and_reads_a_bare_ranking() {
        let server = MockServer::start();
        let mut mock = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/rerank")
                .json_body(json!({"query": "q", "texts": ["a", "b", "c"], "truncate": true}));
            then.status(200).json_body(json!([
                {"index": 1, "score": 0.9}, {"index": 0, "score": 0.2}, {"index": 2, "score": -3.5}]));
        });
        let tei = client_for(RerankApi::Tei, &server, None);
        let (ranked, spent) = tei.rerank("q", &documents(), 2).await.expect("reranks");
        assert_eq!(ranked, vec![(1, 0.9), (0, 0.2)], "capped at top_n, which TEI is not sent");
        assert_eq!(spent.priced.searches, 1);
        mock.assert();
        mock.delete();
        server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!([{"index": 0, "score": 0.9}]));
        });
        let error = client(&server, None).rerank("q", &documents(), 2).await.expect_err("shape of the other api");
        assert!(matches!(error, RerankError::Response(_)), "{error}");
    }

    #[tokio::test]
    async fn openrouter_usage_is_read() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!({"id": "gen-rerank-1", "model": "cohere/rerank-5-fast",
                "provider": "Cohere", "results": [{"index": 0, "relevance_score": 0.7, "document": {"text": "a"}}],
                "usage": {"search_units": 1, "total_tokens": 150, "cost": 0.000003}}));
        });
        let (_, spent) = client(&server, None).rerank("q", &documents(), 1).await.expect("reranks");
        assert_eq!((spent.charged.input_tokens, spent.charged.searches), (150, 1));
        assert_eq!(spent.charged_cost, 0.000003);
    }

    #[tokio::test]
    async fn extra_fields_are_ignored_and_results_are_capped() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!({"id": "x", "model": "bge", "usage": {"total_tokens": 3}, "results": [
                {"index": 1, "relevance_score": 0.5, "document": {"text": "b"}},
                {"index": 0, "relevance_score": 0.7}, {"index": 2, "relevance_score": 0.2}]}));
        });
        let (ranked, spent) = client(&server, None).rerank("q", &documents(), 1).await.expect("reranks");
        assert_eq!(ranked, vec![(0, 0.7)]);
        assert_eq!((spent.priced.input_tokens, spent.priced.unreported), (3, 0), "usage.total_tokens");
        let (ranked, spent) = client(&server, None).rerank("q", &[], 1).await.expect("empty");
        assert!(ranked.is_empty() && spent.is_empty(), "no request without documents");
    }

    #[tokio::test]
    async fn cohere_search_units_are_read() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!({"results": [{"index": 0, "relevance_score": 0.7}],
                "meta": {"billed_units": {"search_units": 2}}}));
        });
        let (_, spent) = client(&server, None).rerank("q", &documents(), 1).await.expect("reranks");
        assert_eq!(spent.priced.searches, 2);
    }

    #[tokio::test]
    async fn invalid_results_and_client_errors_fail_without_retry() {
        let server = MockServer::start();
        let mut bad = server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!({"results": [{"index": 7, "relevance_score": 0.5}]}));
        });
        let error = client(&server, None).rerank("q", &documents(), 3).await.expect_err("out of range");
        assert!(matches!(error, RerankError::Response(_)), "{error}");
        bad.delete();
        let mut duplicate = server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(200).json_body(json!({"results": [
                {"index": 1, "relevance_score": 0.5}, {"index": 1, "relevance_score": 0.4}]}));
        });
        assert!(client(&server, None).rerank("q", &documents(), 3).await.is_err(), "duplicate index");
        duplicate.delete();
        let rejected = server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(400).body("unknown model");
        });
        let error = client(&server, None).rerank("q", &documents(), 3).await.expect_err("400");
        assert!(error.to_string().contains("400") && error.to_string().contains("unknown model"), "{error}");
        rejected.assert_calls(1);
    }

    #[tokio::test]
    async fn server_errors_are_retried() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(503);
        });
        assert!(client(&server, None).rerank("q", &documents(), 3).await.is_err());
        mock.assert_calls(MODEL_RETRY.total_attempts.get() as usize);
    }

    #[tokio::test]
    async fn a_rate_limit_asking_for_more_than_a_minute_fails_at_once() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/rerank");
            then.status(429).header("retry-after", "120").body("busy");
        });
        let error = client(&server, None).rerank("q", &documents(), 3).await.expect_err("limited");
        assert!(error.is_rate_limited(), "{error}");
        mock.assert_calls(1);
    }

    /// Against a live `/rerank` server: `RERANK_URL=http://localhost:8012/v1 RERANK_MODEL=bge
    /// cargo nextest run --run-ignored only live_rerank`.
    #[tokio::test]
    #[ignore = "needs a running reranker; set RERANK_URL and RERANK_MODEL"]
    async fn live_rerank() {
        let (Ok(url), Ok(model)) = (std::env::var("RERANK_URL"), std::env::var("RERANK_MODEL")) else {
            eprintln!("RERANK_URL or RERANK_MODEL is not set; skipping");
            return;
        };
        let config = RerankerConfig {
            api: RerankApi::Cohere,
            base_url: url.parse().expect("RERANK_URL"),
            model,
            api_key_env: None,
            concurrency: 1,
            prices: Prices::default(),
            min_relevance: None,
        };
        let client = RerankClient::new(&config, None).expect("client");
        let documents = vec![
            "Gardens need regular watering in summer.".to_owned(),
            "The sample mean is an unbiased estimator of the population mean.".to_owned(),
            "Trains leave the station every hour.".to_owned(),
        ];
        let (ranked, _) = client.rerank("Is the sample mean unbiased?", &documents, 3).await.expect("reranks");
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0].0, 1, "the relevant passage ranks first: {ranked:?}");
    }
}
