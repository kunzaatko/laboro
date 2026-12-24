//! OpenAI-compatible embeddings client.
//!
//! One `POST {base_url}/embeddings` per batch with `{"model","input":[...]}`
//! and the configured `"dimensions"`. Results are re-ordered by the
//! response `index`. Rate limits (429), server errors (5xx) and connection
//! failures are retried with a small fixed backoff; everything else fails fast.
//! At most `[embeddings.NAME].concurrency` requests are in flight per client, shared by
//! every caller; a retry keeps its slot. Each response's `usage` is returned with the vectors: in
//! total ([`Tally`]) and split over the batch's texts by length ([`VectorUsage`]).

use std::time::Duration;

use futures::{StreamExt as _, TryStreamExt as _, stream};
use reqwest::{StatusCode, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;

use crate::retry::{MODEL_RETRY, RetryPolicy, Verdict, retry_after_header, retrying};
use crate::semantic::usage::{Kind, Prices, Reported, Tally, VectorUsage};
use crate::text::safe_text;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// The request shape an embedding endpoint speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EmbeddingApi {
    /// `POST {base_url}/embeddings` with `{model, input, dimensions}`: OpenAI and every
    /// OpenAI-compatible server (Ollama, vLLM, llama.cpp, TEI, LM Studio, ...).
    #[default]
    Openai,
}

/// What happened to texts being embedded, for a progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Batch {
    /// This many texts came from the embedding cache, without a request.
    Cached(usize),
    /// A request of this many texts got its slot of the client's limit and was sent.
    Sent(usize),
    /// A request of this many texts was answered.
    Embedded(usize),
}

/// Resolved `[embeddings.NAME]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EmbeddingConfig {
    pub(crate) api: EmbeddingApi,
    pub(crate) base_url: Url,
    pub(crate) model: String,
    /// `model.cache_as`: the model's name in [`Self::identity`] when set.
    pub(crate) cache_as: Option<String>,
    pub(crate) api_key_env: Option<String>,
    pub(crate) dimensions: u32,
    pub(crate) batch_size: usize,
    /// Requests in flight (scheduling only; not a fingerprint input).
    pub(crate) concurrency: usize,
    pub(crate) query_prefix: String,
    pub(crate) document_prefix: String,
    /// Whether the endpoint embeds images (`type = "image"` vectors).
    pub(crate) image: bool,
    /// Images with more pixels get no image vector.
    pub(crate) max_image_pixels: Option<u64>,
    /// Image files with more bytes get no image vector.
    pub(crate) max_image_bytes: Option<u64>,
    /// A chunk text estimated over it leaves out context lines (not a fingerprint input).
    pub(crate) max_input_tokens: Option<u64>,
    /// `price` (reporting only; not a fingerprint or cache input).
    pub(crate) prices: Prices,
}

impl EmbeddingConfig {
    /// What determines the vectors the endpoint returns for a text: the model (its `cache_as` name
    /// when set) and the configured dimensions. The provider is not part of it, so the same model
    /// elsewhere shares the embedding cache, which is keyed by it.
    pub(crate) fn identity(&self) -> serde_json::Value {
        json!({"model": self.cache_model(), "dimensions": self.dimensions})
    }

    fn cache_model(&self) -> &str {
        self.cache_as.as_deref().unwrap_or(&self.model)
    }
}

#[cfg(test)]
impl EmbeddingConfig {
    /// An endpoint with the configuration defaults.
    pub(crate) fn for_test(base_url: &str, model: &str) -> Self {
        Self {
            api: EmbeddingApi::Openai,
            base_url: base_url.parse().expect("url"),
            model: model.to_owned(),
            cache_as: None,
            api_key_env: None,
            dimensions: 4,
            batch_size: 32,
            concurrency: 4,
            query_prefix: String::new(),
            document_prefix: String::new(),
            image: false,
            max_image_pixels: None,
            max_image_bytes: None,
            max_input_tokens: None,
            prices: Prices::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum EmbeddingError {
    #[error("embedding request failed: {0}")]
    Transport(String),
    #[error("embedding endpoint returned HTTP {status}: {body}")]
    Status {
        status: u16,
        body: String,
        /// The response's `Retry-After`.
        retry_after: Option<Duration>,
    },
    #[error("embedding response is invalid: {0}")]
    Response(String),
}

#[derive(Debug)]
pub(crate) struct EmbeddingClient {
    http: reqwest::Client,
    endpoint: String,
    model: String,
    dimensions: u32,
    batch_size: usize,
    /// The most image pixels and decoded image bytes one request may carry, all its images together.
    image_limits: [Option<u64>; 2],
    api_key: Option<SecretString>,
    retry: RetryPolicy,
    /// Requests in flight, shared by every attachment.
    requests: Semaphore,
    concurrency: usize,
}

#[derive(Deserialize)]
struct EmbeddingsResponse {
    data: Vec<EmbeddingItem>,
}

/// What [`EmbeddingClient::embed`] returns: the vectors, each text's share of its request's usage,
/// and the usage of every request sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Embedded {
    pub(crate) vectors: Vec<Vec<f32>>,
    /// Aligned with the texts.
    pub(crate) shares: Vec<VectorUsage>,
    pub(crate) spent: Tally,
}

#[derive(Deserialize)]
struct EmbeddingItem {
    index: usize,
    embedding: Vec<f32>,
}

impl EmbeddingClient {
    pub(crate) fn new(config: &EmbeddingConfig, api_key: Option<SecretString>) -> Result<Self, EmbeddingError> {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| EmbeddingError::Transport(error.without_url().to_string()))?;
        Ok(Self {
            http,
            endpoint: format!("{}/embeddings", config.base_url.as_str().trim_end_matches('/')),
            model: config.model.clone(),
            dimensions: config.dimensions,
            batch_size: config.batch_size,
            image_limits: [config.max_image_pixels, config.max_image_bytes],
            api_key,
            retry: MODEL_RETRY,
            requests: Semaphore::new(config.concurrency.max(1)),
            concurrency: config.concurrency.max(1),
        })
    }

    /// Embeds `texts` in batches of `batch_size`, preserving input order.
    pub(crate) async fn embed(&self, texts: &[String]) -> Result<Embedded, EmbeddingError> {
        self.embed_with(texts, &|_| {}).await
    }

    /// Embeds `texts` like [`Self::embed`], with up to `concurrency` batches in flight (within the
    /// client's shared limit); `progress` sees every batch sent ([`Batch::Sent`]) and answered
    /// ([`Batch::Embedded`]).
    pub(crate) async fn embed_with(
        &self,
        texts: &[String],
        progress: &(dyn Fn(Batch) + Sync),
    ) -> Result<Embedded, EmbeddingError> {
        self.embed_inputs(texts, false, progress).await
    }

    /// Embeds images given as data URLs like [`Self::embed_with`], each as an `image_url` content
    /// part; their usage is image tokens.
    pub(crate) async fn embed_images(
        &self,
        urls: &[String],
        progress: &(dyn Fn(Batch) + Sync),
    ) -> Result<Embedded, EmbeddingError> {
        self.embed_inputs(urls, true, progress).await
    }

    async fn embed_inputs(
        &self,
        inputs: &[String],
        images: bool,
        progress: &(dyn Fn(Batch) + Sync),
    ) -> Result<Embedded, EmbeddingError> {
        // The futures are built before the stream so that the stream holds no closure over
        // borrowed batches (which would keep callers' futures from being `Send`).
        let limits = if images {
            self.image_limits
        } else {
            [None; 2]
        };
        let requests: Vec<_> = batches(inputs, self.batch_size, limits, data_url_sizes)
            .into_iter()
            .map(|batch| self.embed_reported(batch, images, progress))
            .collect();
        let batches: Vec<Embedded> = stream::iter(requests).buffered(self.concurrency).try_collect().await?;
        let mut result = Embedded::default();
        for batch in batches {
            result.vectors.extend(batch.vectors);
            result.shares.extend(batch.shares);
            result.spent.add(&batch.spent);
        }
        Ok(result)
    }

    /// One batch, with its usage split over its texts.
    async fn embed_reported(
        &self,
        batch: &[String],
        images: bool,
        progress: &(dyn Fn(Batch) + Sync),
    ) -> Result<Embedded, EmbeddingError> {
        let (vectors, reported) = self.embed_batch(batch, images, progress).await?;
        let reported = if images {
            reported.as_images()
        } else {
            reported
        };
        progress(Batch::Embedded(batch.len()));
        Ok(Embedded {
            vectors,
            shares: VectorUsage::shares(&reported, batch),
            spent: Tally::of(Kind::Embedding, &reported),
        })
    }

    /// One batch request, retried inside its slot of the shared limit; `progress` hears when it
    /// is sent.
    async fn embed_batch(
        &self,
        batch: &[String],
        images: bool,
        progress: &(dyn Fn(Batch) + Sync),
    ) -> Result<(Vec<Vec<f32>>, Reported), EmbeddingError> {
        let _slot = self
            .requests
            .acquire()
            .await
            .map_err(|error| EmbeddingError::Transport(format!("request limit closed: {error}")))?;
        progress(Batch::Sent(batch.len()));
        let input = if images {
            batch.iter().map(|url| json!({"content": [{"type": "image_url", "image_url": {"url": url}}]})).collect()
        } else {
            json!(batch)
        };
        let body = json!({"model": self.model, "input": input, "dimensions": self.dimensions});
        let (response, reported) = retrying(&self.retry, || self.post(&body), verdict).await?;
        Ok((self.ordered(response, batch.len())?, reported))
    }

    async fn post(&self, body: &serde_json::Value) -> Result<(EmbeddingsResponse, Reported), EmbeddingError> {
        let mut request = self.http.post(&self.endpoint).json(body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key.expose_secret());
        }
        let response =
            request.send().await.map_err(|error| EmbeddingError::Transport(error.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after_header(response.headers());
            let text = response.text().await.unwrap_or_default();
            return Err(EmbeddingError::Status {
                status: status.as_u16(),
                body: safe_text(&text.chars().take(200).collect::<String>()),
                retry_after,
            });
        }
        let value: serde_json::Value =
            response.json().await.map_err(|error| EmbeddingError::Response(error.without_url().to_string()))?;
        let reported = Reported::embedding(&value);
        let parsed = serde_json::from_value(value).map_err(|error| EmbeddingError::Response(error.to_string()))?;
        Ok((parsed, reported))
    }

    /// Orders the items by `index` and checks count and vector sizes.
    fn ordered(&self, response: EmbeddingsResponse, expected: usize) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        let mut slots: Vec<Option<Vec<f32>>> = vec![None; expected];
        for item in response.data {
            let slot = slots
                .get_mut(item.index)
                .ok_or_else(|| EmbeddingError::Response(format!("index {} out of range", item.index)))?;
            if slot.replace(item.embedding).is_some() {
                return Err(EmbeddingError::Response(format!("duplicate index {}", item.index)));
            }
        }
        let vectors: Vec<Vec<f32>> = slots
            .into_iter()
            .collect::<Option<_>>()
            .ok_or_else(|| EmbeddingError::Response(format!("expected {expected} embeddings")))?;
        let width = self.dimensions as usize;
        if vectors.iter().any(|vector| vector.len() != width) {
            return Err(EmbeddingError::Response(format!(
                "embedding size differs from the configured {width} dimensions"
            )));
        }
        Ok(vectors)
    }
}

fn verdict(error: &EmbeddingError) -> Verdict {
    match error {
        EmbeddingError::Transport(_) => Verdict::Retry(None),
        EmbeddingError::Status {
            status,
            retry_after,
            ..
        } if *status == StatusCode::TOO_MANY_REQUESTS.as_u16() || *status >= 500 => Verdict::Retry(*retry_after),
        EmbeddingError::Status {
            ..
        }
        | EmbeddingError::Response(_) => Verdict::Final,
    }
}

impl EmbeddingError {
    /// The endpoint answered 429 (to the last of its retries).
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

/// `inputs` in order, in batches of at most `size`; a batch also closes before the input that
/// would take one of its summed `sizes` (pixels, bytes) over its limit (an input alone over one is
/// a batch of its own).
fn batches(inputs: &[String], size: usize, limits: [Option<u64>; 2], sizes: fn(&str) -> [u64; 2]) -> Vec<&[String]> {
    let size = size.max(1);
    if limits == [None; 2] {
        return inputs.chunks(size).collect();
    }
    let mut out = Vec::new();
    let (mut start, mut totals) = (0, [0u64; 2]);
    for (index, input) in inputs.iter().enumerate() {
        let input_sizes = sizes(input);
        let over = (0..2).any(|i| limits[i].is_some_and(|limit| totals[i] + input_sizes[i] > limit));
        if index > start && (index - start == size || over) {
            out.push(&inputs[start..index]);
            (start, totals) = (index, [0; 2]);
        }
        totals = [totals[0] + input_sizes[0], totals[1] + input_sizes[1]];
    }
    if start < inputs.len() {
        out.push(&inputs[start..]);
    }
    out
}

/// The pixels and decoded bytes of the image in a base64 data URL; 0 for what cannot be read.
fn data_url_sizes(url: &str) -> [u64; 2] {
    use base64::Engine as _;
    url.split_once(";base64,")
        .and_then(|(_, data)| base64::engine::general_purpose::STANDARD.decode(data).ok())
        .map_or([0; 2], |bytes| [crate::semantic::cache::image_pixels(&bytes).unwrap_or(0), bytes.len() as u64])
}

#[cfg(test)]
mod tests {
    use httpmock::prelude::*;
    use serde_json::json;

    use super::*;

    fn client(server: &MockServer, dimensions: u32, batch_size: usize, key: Option<&str>) -> EmbeddingClient {
        limited_client(server, dimensions, batch_size, key, 4)
    }

    fn limited_client(
        server: &MockServer,
        dimensions: u32,
        batch_size: usize,
        key: Option<&str>,
        concurrency: usize,
    ) -> EmbeddingClient {
        let config = EmbeddingConfig {
            dimensions,
            batch_size,
            concurrency,
            ..EmbeddingConfig::for_test(&server.url("/v1/"), "m")
        };
        let mut client =
            EmbeddingClient::new(&config, key.map(|key| SecretString::from(key.to_owned()))).expect("client");
        client.retry = crate::retry::RetryPolicy {
            base_delay: Duration::from_millis(1),
            cap: Duration::from_millis(1),
            ..MODEL_RETRY
        };
        client
    }

    fn texts(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("t{index}")).collect()
    }

    #[tokio::test]
    async fn orders_by_index_batches_and_sends_bearer_and_dimensions() {
        let server = MockServer::start();
        let first = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/embeddings")
                .header("authorization", "Bearer secret")
                .json_body(json!({"model": "m", "input": ["t0", "t1"], "dimensions": 2}));
            then.status(200).json_body(json!({"data": [
                {"index": 1, "embedding": [1.0, 1.0]}, {"index": 0, "embedding": [0.0, 0.0]}]}));
        });
        let second = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings").json_body(json!({"model": "m", "input": ["t2"], "dimensions": 2}));
            then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [2.0, 2.0]}]}));
        });
        let embedded = client(&server, 2, 2, Some("secret")).embed(&texts(3)).await.expect("embeds");
        assert_eq!(embedded.vectors, vec![vec![0.0, 0.0], vec![1.0, 1.0], vec![2.0, 2.0]]);
        assert!(embedded.shares.iter().all(|share| !share.is_known()), "no usage reported");
        assert_eq!(embedded.spent.priced.requests, 2);
        assert_eq!(embedded.spent.priced.unreported, 2);
        first.assert();
        second.assert();
    }

    #[test]
    fn image_batches_close_before_their_pixels_or_bytes_pass_the_limits() {
        // Each input is "pixels/bytes".
        let inputs: Vec<String> =
            ["30/5", "30/5", "30/5", "50/5", "10/40", "10/40", "10/5", "10/5"].iter().map(|s| s.to_string()).collect();
        let parsed: fn(&str) -> [u64; 2] = |input| {
            let (pixels, bytes) = input.split_once('/').unwrap_or_default();
            [pixels.parse().unwrap_or(0), bytes.parse().unwrap_or(0)]
        };
        let sizes = |limits| batches(&inputs, 3, limits, parsed).iter().map(|batch| batch.len()).collect::<Vec<_>>();
        assert_eq!(sizes([None, None]), [3, 3, 2], "only the batch size without limits");
        assert_eq!(sizes([Some(60), None]), [2, 1, 2, 3], "30+30, 30, 50+10, 10+10+10");
        assert_eq!(sizes([Some(20), None]), [1, 1, 1, 1, 2, 2], "an input over the limit goes alone");
        assert_eq!(sizes([None, Some(50)]), [3, 2, 3], "5+5+5, 5+40, 40+5+5");
        assert_eq!(sizes([Some(60), Some(44)]), [2, 1, 1, 1, 1, 2], "whichever limit closes first");
        let url = format!("data:image/png;base64,{}", {
            use base64::Engine as _;
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            png.extend(7000u32.to_be_bytes());
            png.extend(8200u32.to_be_bytes());
            base64::engine::general_purpose::STANDARD.encode(png)
        });
        assert_eq!(data_url_sizes(&url), [57_400_000, 24]);
        assert_eq!(data_url_sizes("data:image/png;base64,!"), [0, 0]);
    }

    #[tokio::test]
    async fn images_are_sent_as_content_parts_and_count_as_image_tokens() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings").json_body(json!({"model": "m", "dimensions": 2, "input": [
                {"content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]},
                {"content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}]}]}));
            then.status(200).json_body(json!({"data": [
                {"index": 0, "embedding": [0.0, 1.0]}, {"index": 1, "embedding": [1.0, 0.0]}],
                "usage": {"prompt_tokens": 700}}));
        });
        let urls = vec!["data:image/png;base64,AA==".to_owned(), "data:image/png;base64,AAAA".to_owned()];
        let embedded = client(&server, 2, 8, None).embed_images(&urls, &|_| {}).await.expect("embeds");
        assert_eq!(embedded.vectors, vec![vec![0.0, 1.0], vec![1.0, 0.0]]);
        assert_eq!((embedded.spent.priced.input_tokens, embedded.spent.priced.image_tokens), (0, 700));
        let image_tokens: Vec<Option<u64>> = embedded.shares.iter().map(|share| share.image_tokens).collect();
        assert_eq!(image_tokens.iter().flatten().sum::<u64>(), 700);
        assert!(embedded.shares.iter().all(|share| share.tokens.is_none()));
        mock.assert();
    }

    #[tokio::test]
    async fn retries_rate_limits_then_gives_up_after_the_last_attempt() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings");
            then.status(429).body("slow down");
        });
        let error = client(&server, 1, 32, None).embed(&texts(1)).await.expect_err("fails");
        assert!(
            matches!(
                error,
                EmbeddingError::Status {
                    status: 429,
                    ..
                }
            ),
            "{error}"
        );
        mock.assert_calls(MODEL_RETRY.total_attempts.get() as usize);
    }

    #[tokio::test]
    async fn client_errors_are_not_retried_and_mismatches_are_rejected() {
        let server = MockServer::start();
        let mut bad = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings");
            then.status(400).body("no such model");
        });
        let error = client(&server, 1, 32, None).embed(&texts(1)).await.expect_err("fails");
        assert!(error.to_string().contains("400") && error.to_string().contains("no such model"));
        bad.assert_calls(1);
        bad.delete();

        server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings");
            then.status(200).json_body(json!({"data": [{"index": 0, "embedding": [1.0]}]}));
        });
        let error = client(&server, 1, 32, None).embed(&texts(2)).await.expect_err("count mismatch");
        assert!(matches!(error, EmbeddingError::Response(_)));
        let error = client(&server, 2, 32, None).embed(&texts(1)).await.expect_err("size mismatch");
        assert!(matches!(error, EmbeddingError::Response(_)));
    }

    #[tokio::test]
    async fn server_errors_are_retried() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings");
            then.status(503);
        });
        assert!(client(&server, 1, 32, None).embed(&texts(1)).await.is_err());
        mock.assert_calls(MODEL_RETRY.total_attempts.get() as usize);
    }

    #[tokio::test]
    async fn requests_in_flight_stay_within_the_limit_shared_by_all_callers() {
        const DELAY: Duration = Duration::from_millis(150);
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings");
            then.status(200).delay(DELAY).json_body(json!({"data": [{"index": 0, "embedding": [1.0]}]}));
        });
        let client = limited_client(&server, 1, 1, None, 2);
        let finished = std::sync::Mutex::new(0);
        let count = |batch: Batch| {
            if let Batch::Embedded(size) = batch {
                *finished.lock().expect("lock") += size;
            }
        };
        let started = std::time::Instant::now();
        // Two attachments of four batches each against a limit of two: at least four rounds.
        let (one, two) = (texts(4), texts(4));
        let (first, second) = tokio::join!(client.embed_with(&one, &count), client.embed(&two));
        let elapsed = started.elapsed();
        assert_eq!(first.expect("first").vectors.len(), 4);
        assert_eq!(second.expect("second").vectors.len(), 4);
        mock.assert_calls(8);
        assert_eq!(*finished.lock().expect("lock"), 4, "every finished batch is reported");
        assert!(elapsed >= DELAY * 4, "at most two requests in flight: {elapsed:?}");
        assert!(elapsed < DELAY * 8, "requests overlap: {elapsed:?}");
    }

    #[tokio::test]
    async fn concurrent_batches_keep_the_input_order() {
        let server = MockServer::start();
        for index in 0..4 {
            server.mock(move |when, then| {
                when.method(POST)
                    .path("/v1/embeddings")
                    .json_body(json!({"model": "m", "input": [format!("t{index}")], "dimensions": 1}));
                // Later batches answer first.
                then.status(200)
                    .delay(Duration::from_millis(40 * (4 - index)))
                    .json_body(json!({"data": [{"index": 0, "embedding": [index as f32]}]}));
            });
        }
        let vectors = limited_client(&server, 1, 1, None, 4).embed(&texts(4)).await.expect("embeds").vectors;
        assert_eq!(vectors, vec![vec![0.0], vec![1.0], vec![2.0], vec![3.0]]);
    }

    #[tokio::test]
    async fn reported_usage_is_split_over_the_batch_and_summed() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST)
                .path("/v1/embeddings")
                .json_body(json!({"model": "m", "input": ["aa", "bbbbbb"], "dimensions": 1}));
            then.status(200).json_body(json!({
                "data": [{"index": 0, "embedding": [1.0]}, {"index": 1, "embedding": [2.0]}],
                "usage": {"prompt_tokens": 8, "total_tokens": 8}}));
        });
        // OpenRouter adds the cost it charged.
        server.mock(|when, then| {
            when.method(POST).path("/v1/embeddings").json_body(json!({"model": "m", "input": ["c"], "dimensions": 1}));
            then.status(200).json_body(json!({
                "data": [{"index": 0, "embedding": [3.0]}],
                "usage": {"prompt_tokens": 3, "cost": 0.0004}}));
        });
        let texts = vec!["aa".to_owned(), "bbbbbb".to_owned(), "c".to_owned()];
        let embedded = client(&server, 1, 2, None).embed(&texts).await.expect("embeds");
        let tokens: Vec<Option<u64>> = embedded.shares.iter().map(|share| share.tokens).collect();
        assert_eq!(tokens, [Some(2), Some(6), Some(3)]);
        assert_eq!(embedded.shares[2].cost, Some(0.0004));
        assert_eq!(embedded.shares[0].cost, None, "no cost was reported for the first batch");
        assert_eq!(embedded.spent.priced.input_tokens, 8);
        assert_eq!(embedded.spent.charged.input_tokens, 3);
        assert_eq!(embedded.spent.charged_cost, 0.0004);
        assert_eq!(embedded.spent.total().requests, 2);
    }
}
