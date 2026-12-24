//! HTTP client for the MinerU 4.x `/v1/tasks` API.
//!
//! One PDF per task: create, upload, poll, download. The requests to the configured server go
//! through the client generated from `openapi/mineru-api.json` (MinerU's own OpenAPI document,
//! converted to OpenAPI 3.0 by `build_support/mineru_openapi.py`). Upload and result URLs the
//! server names on another origin get a minimal hand-written request. The optional bearer key is
//! sent only to the configured origin and redirects are never followed, so the key cannot leak to
//! another host. The client reports each PDF's phases ([`MineruEvent`]) with the server's own
//! parse timing. A request that gets no answer is sent again; when the server stops answering
//! altogether, the client gives up for the rest of the run ([`MineruError::Gone`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures::TryStreamExt as _;
use progenitor_client::Error as ApiError;
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Method, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::{MineruConfig, ParseTimeout};
use crate::semantic::progress::MineruEvent;

/// The client generated from `openapi/mineru-api.json` by `build.rs`.
mod generated {
    #![allow(
        dead_code,
        unused_imports,
        clippy::all,
        clippy::pedantic,
        clippy::nursery,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        reason = "generated code"
    )]
    include!(concat!(env!("OUT_DIR"), "/mineru.rs"));
}

use generated::types::{self, TaskFileDetailStatus as FileStatus};

/// The longest wait between two status polls of a file whose status does not change.
const MAX_POLL_INTERVAL: Duration = Duration::from_secs(4);
/// How much longer each poll that finds the same status waits.
const POLL_BACKOFF: f64 = 1.5;
/// The deadline of a health check.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(10);
/// The deadline of any other request: a poll, an upload or a download.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Requests in a row, over the whole run, that get no answer before the server counts as gone:
/// with [`RETRY_DELAY`], 30 s to a minute of a server refusing connections.
const MAX_FAILURES: u32 = 15;
/// The wait before a request that got no answer is sent again.
const RETRY_DELAY: Duration = Duration::from_secs(4);

#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruError {
    #[error("MinerU server at {url} is not usable: {detail}")]
    Health {
        url: String,
        detail: String,
    },
    #[error("MinerU request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("MinerU API error {code}: {message}")]
    Api {
        code: String,
        message: String,
    },
    #[error("MinerU returned HTTP {status}: {body}")]
    UnexpectedStatus {
        status: u16,
        body: String,
    },
    #[error("MinerU failed to parse the file ({code}): {message}")]
    FileFailed {
        code: String,
        message: String,
    },
    #[error("MinerU did not finish parsing within {0:?} (`[mineru].parse_timeout`); the task was cancelled")]
    Timeout(Duration),
    #[error(
        "MinerU's own per-file limit stopped the parse; start `mineru-api` with a higher `--task-timeout` (default 1 h)"
    )]
    ServerTimeout,
    #[error("MinerU at {url} stopped answering after {attempts} attempts")]
    Gone {
        url: String,
        attempts: u32,
    },
    #[error("unexpected MinerU response: {0}")]
    Protocol(String),
}

/// The error envelope MinerU answers with, for the hand-written requests and unexpected statuses.
#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    code: String,
    #[serde(default)]
    message: String,
}

/// The body of a generated operation's documented error response.
trait Envelope {
    fn into_error(self, status: u16) -> MineruError;
}

impl Envelope for types::ErrorResponse {
    fn into_error(self, _status: u16) -> MineruError {
        MineruError::Api {
            code: self.error.code.to_string(),
            message: self.error.message,
        }
    }
}

impl Envelope for () {
    fn into_error(self, status: u16) -> MineruError {
        MineruError::UnexpectedStatus {
            status,
            body: String::new(),
        }
    }
}

/// Maps a generated operation's error, reading the server's envelope where there is one.
async fn failure<E: Envelope>(error: ApiError<E>) -> MineruError {
    match error {
        ApiError::ErrorResponse(response) => {
            let status = response.status().as_u16();
            response.into_inner().into_error(status)
        }
        ApiError::UnexpectedResponse(response) => status_error(response).await,
        ApiError::CommunicationError(error) | ApiError::ResponseBodyError(error) | ApiError::InvalidUpgrade(error) => {
            MineruError::Http(error)
        }
        ApiError::InvalidResponsePayload(_, error) => MineruError::Protocol(error.to_string()),
        ApiError::InvalidRequest(message) | ApiError::Custom(message) => MineruError::Protocol(message),
    }
}

/// A request that got no answer, or only part of one, and is worth sending again: the server can
/// reset idle keep-alive connections while its models run, or cut a response off.
fn transient(error: &MineruError) -> bool {
    matches!(error, MineruError::Http(error)
        if error.is_connect() || error.is_request() || error.is_timeout() || error.is_body() || error.is_decode())
}

/// Where a URL the server named leads.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// The configured server's upload endpoint.
    Upload {
        task_id: String,
        file_id: String,
    },
    /// The configured server's result endpoint.
    Content {
        file_id: String,
    },
    /// Anywhere else: a hand-written request, with the key only on the configured origin.
    Other(Url),
}

pub(crate) struct MineruClient {
    /// The generated client, on the configured server with its key.
    api: generated::Client,
    /// The same HTTP client, for hand-written requests to the configured origin.
    keyed: reqwest::Client,
    /// An HTTP client without the key, for other origins.
    plain: reqwest::Client,
    base: Url,
    tier: types::CreateTaskRequestTier,
    ocr_mode: types::CreateTaskRequestOcrMode,
    parse_timeout: ParseTimeout,
    poll_interval: Duration,
    /// Requests in a row that got no answer, over every document.
    failures: AtomicU32,
    retry_delay: Duration,
}

impl MineruClient {
    pub(crate) fn new(config: &MineruConfig, api_key: Option<SecretString>) -> Result<Self, MineruError> {
        let builder = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(REQUEST_TIMEOUT)
        };
        let mut headers = HeaderMap::new();
        if let Some(key) = api_key {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", key.expose_secret()))
                .map_err(|_| MineruError::Protocol("the MinerU API key is not a valid header value".to_owned()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let keyed = builder().default_headers(headers).build()?;
        let mut base = config.url.clone();
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        let api = generated::Client::new_with_client(base.as_str().trim_end_matches('/'), keyed.clone());
        let unknown = |what: &str| MineruError::Protocol(format!("the server's API has no {what}"));
        Ok(Self {
            api,
            keyed,
            plain: builder().build()?,
            base,
            tier: config.tier.as_str().parse().map_err(|_| unknown("such tier"))?,
            ocr_mode: config.ocr_mode.as_str().parse().map_err(|_| unknown("such OCR mode"))?,
            parse_timeout: config.parse_timeout,
            poll_interval: config.poll_interval,
            failures: AtomicU32::new(0),
            retry_delay: RETRY_DELAY,
        })
    }

    /// Checks `GET /v1/health` for `status: "ok"`.
    pub(crate) async fn health(&self) -> Result<(), MineruError> {
        let unusable = |detail: String| MineruError::Health {
            url: self.base.to_string(),
            detail,
        };
        let answer = tokio::time::timeout(HEALTH_TIMEOUT, self.api.get_health().send())
            .await
            .map_err(|_| unusable(format!("no answer within {HEALTH_TIMEOUT:?}")))?;
        match answer {
            Ok(health) if health.status == "ok" => Ok(()),
            Ok(health) => Err(unusable(format!("status is {:?}, expected \"ok\"", health.status))),
            Err(ApiError::CommunicationError(error)) => Err(unusable(error.without_url().to_string())),
            Err(ApiError::InvalidResponsePayload(_, error)) => {
                Err(unusable(format!("unreadable health response: {error}")))
            }
            Err(error) => Err(unusable(match error.status() {
                Some(status) => format!("HTTP {}", status.as_u16()),
                None => failure(error).await.to_string(),
            })),
        }
    }

    /// Parses one PDF of `pages` pages and returns the server's result ZIP unchanged, reporting
    /// its phases to `report`. Its parse may take `[mineru].parse_timeout` for its pages.
    pub(crate) async fn extract(
        &self,
        file_name: &str,
        pdf: Bytes,
        pages: u32,
        report: &(dyn Fn(MineruEvent) + Sync),
    ) -> Result<Vec<u8>, MineruError> {
        let task = self.create_task(file_name, &pdf).await?;
        self.upload(&task, pdf, report).await?;
        let result_url = self.wait(&task.task_id, self.parse_timeout.for_pages(pages), report).await?;
        self.download(&result_url, report).await
    }

    /// Runs `attempt` until the server answers. A request without an answer (refused, dropped,
    /// timed out or cut off) is sent again after the retry delay; [`MAX_FAILURES`] of them in a
    /// row, counted over every document, end the run: this and every later request fail with
    /// [`MineruError::Gone`]. Any answer resets the count.
    async fn retrying<T, F>(&self, mut attempt: impl FnMut() -> F) -> Result<T, MineruError>
    where
        F: Future<Output = Result<T, MineruError>>,
    {
        loop {
            if self.failures.load(Ordering::Relaxed) >= MAX_FAILURES {
                return Err(MineruError::Gone {
                    url: self.base.to_string(),
                    attempts: MAX_FAILURES,
                });
            }
            match attempt().await {
                Err(error) if transient(&error) => {
                    if self.failures.fetch_add(1, Ordering::Relaxed) + 1 < MAX_FAILURES {
                        tracing::debug!(%error, "MinerU request got no answer; retrying");
                        tokio::time::sleep(self.retry_delay).await;
                    }
                }
                answer => {
                    self.failures.store(0, Ordering::Relaxed);
                    return answer;
                }
            }
        }
    }

    /// Where a server-provided URL (relative or absolute) leads.
    fn route(&self, url: &str) -> Result<Route, MineruError> {
        let url =
            self.base.join(url).map_err(|error| MineruError::Protocol(format!("invalid URL {url:?}: {error}")))?;
        let local = (url.origin() == self.base.origin() && url.query().is_none() && url.fragment().is_none())
            .then(|| url.path().strip_prefix(self.base.path()))
            .flatten()
            .map(|path| path.split('/').collect::<Vec<_>>());
        let id = |segment: &str| (!segment.is_empty() && !segment.contains('%')).then(|| segment.to_owned());
        let route = match local.as_deref() {
            Some(["v1", "tasks", task, "uploads", file]) => {
                id(task).zip(id(file)).map(|(task_id, file_id)| Route::Upload {
                    task_id,
                    file_id,
                })
            }
            Some(["v1", "files", file, "content"]) => id(file).map(|file_id| Route::Content {
                file_id,
            }),
            _ => None,
        };
        Ok(route.unwrap_or(Route::Other(url)))
    }

    /// A hand-written request, carrying the key only when it targets the configured origin.
    fn request(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        let http = if url.origin() == self.base.origin() {
            &self.keyed
        } else {
            &self.plain
        };
        http.request(method, url)
    }

    async fn create_task(&self, file_name: &str, pdf: &[u8]) -> Result<types::CreateTaskResponse, MineruError> {
        let invalid = |what: &str| MineruError::Protocol(format!("the server does not accept this {what}"));
        let file = types::TaskFileInput {
            bytes: std::num::NonZeroU64::new(pdf.len() as u64),
            file_name: file_name.parse().map_err(|_| invalid("file name"))?,
            page_range: None,
            sha256sum: Some(hex::encode(Sha256::digest(pdf)).parse().map_err(|_| invalid("checksum"))?),
            url: None,
        };
        let body = types::CreateTaskRequest {
            files: vec![file],
            ocr_mode: self.ocr_mode,
            output_formats: vec![types::CreateTaskRequestOutputFormatsItem::Default],
            page_range: String::new(),
            tier: Some(self.tier),
        };
        let body = &body;
        self.retrying(|| async move {
            match self.api.create_task().body(body.clone()).send().await {
                Ok(task) => Ok(task.into_inner()),
                Err(error) => Err(failure(error).await),
            }
        })
        .await
    }

    /// Uploads the bytes when the server asks for them. A server that already holds a file with
    /// the same `sha256sum` starts the task without an upload step.
    async fn upload(
        &self,
        task: &types::CreateTaskResponse,
        pdf: Bytes,
        report: &(dyn Fn(MineruEvent) + Sync),
    ) -> Result<(), MineruError> {
        let file = task.files.first().ok_or_else(|| MineruError::Protocol("task response has no files".to_owned()))?;
        let Some(upload) = file.upload.as_ref() else {
            if file.status == types::CreatedTaskFileStatus::WaitingFile {
                return Err(MineruError::Protocol("task response has no upload instructions".to_owned()));
            }
            return Ok(());
        };
        report(MineruEvent::Uploading {
            bytes: pdf.len() as u64,
        });
        let pdf = &pdf;
        match self.route(&upload.url)? {
            Route::Upload {
                task_id,
                file_id,
            } if only_octet_stream(&upload.headers) => {
                let (task_id, file_id) = (&task_id, &file_id);
                self.retrying(|| async move {
                    let sent =
                        self.api.upload_task_file().task_id(task_id).file_id(file_id).body(pdf.clone()).send().await;
                    match sent {
                        Ok(_) => Ok(()),
                        Err(error) => Err(failure(error).await),
                    }
                })
                .await?;
            }
            route => {
                let url = match route {
                    Route::Other(url) => url,
                    _ => self.base.join(&upload.url).map_err(|error| MineruError::Protocol(error.to_string()))?,
                };
                let url = &url;
                self.retrying(|| async move {
                    let mut request = self.request(Method::PUT, url.clone());
                    for (name, value) in &upload.headers {
                        request = request.header(name, value);
                    }
                    ensure_success(request.body(pdf.clone()).send().await?).await.map(drop)
                })
                .await?;
            }
        }
        report(MineruEvent::Uploaded);
        Ok(())
    }

    /// Polls until the file is final, reporting its status changes; returns its result URL. The
    /// interval grows while the status stays the same and starts over when it changes. Once the
    /// file runs, it has `limit` to finish; queueing does not count.
    async fn wait(
        &self,
        task_id: &str,
        limit: Duration,
        report: &(dyn Fn(MineruEvent) + Sync),
    ) -> Result<String, MineruError> {
        let mut interval = self.poll_interval;
        let mut last: Option<FileStatus> = None;
        let mut deadline: Option<Instant> = None;
        loop {
            let task = self
                .retrying(|| async move {
                    match self.api.get_task().task_id(task_id).send().await {
                        Ok(task) => Ok(task.into_inner()),
                        Err(error) => Err(failure(error).await),
                    }
                })
                .await?;
            if let Some(error) = task.error {
                return Err(MineruError::Api {
                    code: error.code.to_string(),
                    message: error.message,
                });
            }
            let file =
                task.files.first().ok_or_else(|| MineruError::Protocol("task status has no files".to_owned()))?;
            tracing::trace!(task_id, status = %file.status, "MinerU poll");
            if let Some(error) = &file.error {
                if error.code.to_string() == "task_timeout" {
                    return Err(MineruError::ServerTimeout);
                }
                return Err(MineruError::FileFailed {
                    code: error.code.to_string(),
                    message: error.message.clone(),
                });
            }
            if last == Some(file.status) {
                interval = interval.mul_f64(POLL_BACKOFF).min(MAX_POLL_INTERVAL.max(self.poll_interval));
            } else {
                interval = self.poll_interval;
                match file.status {
                    FileStatus::Pending | FileStatus::WaitingFile => report(MineruEvent::Queued),
                    FileStatus::Running => {
                        deadline.get_or_insert_with(|| Instant::now() + limit);
                        report(MineruEvent::Parsing);
                    }
                    FileStatus::Completed | FileStatus::Failed | FileStatus::Canceled => {}
                }
            }
            last = Some(file.status);
            match file.status {
                FileStatus::Completed => {
                    report(parsed(&task, file));
                    return file
                        .result_url
                        .clone()
                        .ok_or_else(|| MineruError::Protocol("completed file has no result_url".to_owned()));
                }
                status @ (FileStatus::Failed | FileStatus::Canceled) => {
                    return Err(MineruError::FileFailed {
                        code: status.to_string(),
                        message: format!("file ended with status {status}"),
                    });
                }
                FileStatus::Pending | FileStatus::WaitingFile | FileStatus::Running => {
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        self.cancel(task_id).await;
                        return Err(MineruError::Timeout(limit));
                    }
                    tokio::time::sleep(interval).await;
                }
            }
        }
    }

    async fn download(&self, result_url: &str, report: &(dyn Fn(MineruEvent) + Sync)) -> Result<Vec<u8>, MineruError> {
        let announced = |headers: &HeaderMap| {
            headers.get(CONTENT_LENGTH).and_then(|value| value.to_str().ok()).and_then(|value| value.parse().ok())
        };
        let zip = match self.route(result_url)? {
            Route::Content {
                file_id,
            } => {
                let file_id = &file_id;
                self.retrying(|| async move {
                    let response = match self.api.get_file_content().file_id(file_id).send().await {
                        Ok(response) => response,
                        Err(error) => return Err(failure(error).await),
                    };
                    report(MineruEvent::Downloading {
                        bytes: announced(response.headers()),
                    });
                    let chunks: Vec<Bytes> = response.into_inner_stream().try_collect().await?;
                    Ok(chunks.concat())
                })
                .await?
            }
            route => {
                let url = match route {
                    Route::Other(url) => url,
                    _ => self.base.join(result_url).map_err(|error| MineruError::Protocol(error.to_string()))?,
                };
                let url = &url;
                self.retrying(|| async move {
                    let response = ensure_success(self.request(Method::GET, url.clone()).send().await?).await?;
                    report(MineruEvent::Downloading {
                        bytes: announced(response.headers()),
                    });
                    Ok(response.bytes().await?.to_vec())
                })
                .await?
            }
        };
        report(MineruEvent::Downloaded {
            bytes: zip.len() as u64,
        });
        Ok(zip)
    }

    /// Best-effort cancellation; failures are ignored.
    async fn cancel(&self, task_id: &str) {
        let _ = tokio::time::timeout(Duration::from_secs(10), self.api.cancel_task().task_id(task_id).send()).await;
    }
}

/// Whether an upload's headers are only what the generated operation sends itself.
fn only_octet_stream(headers: &HashMap<String, String>) -> bool {
    headers.iter().all(|(name, value)| {
        name.eq_ignore_ascii_case(CONTENT_TYPE.as_str()) && value.eq_ignore_ascii_case("application/octet-stream")
    })
}

/// The parse's end with the server's timing: its parse duration, else the task's start to end,
/// and the task's span on the server's clock.
fn parsed(task: &types::TaskDetailResponse, file: &types::TaskFileDetail) -> MineruEvent {
    let seconds = |stamp: &Option<String>| {
        stamp
            .as_deref()
            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
            .map(|time| time.timestamp_millis() as f64 / 1000.0)
    };
    let span = seconds(&task.started_at).zip(seconds(&task.finished_at)).filter(|(start, end)| end >= start);
    let reported = file.parse.as_ref().and_then(|parse| parse.duration_ms).and_then(|ms| u64::try_from(ms).ok());
    let took = reported
        .map(Duration::from_millis)
        .or_else(|| span.and_then(|(start, end)| Duration::try_from_secs_f64(end - start).ok()));
    MineruEvent::Parsed {
        took,
        span,
    }
}

/// Maps a non-success status to the server's error envelope when present.
async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response, MineruError> {
    if response.status().is_success() {
        return Ok(response);
    }
    Err(status_error(response).await)
}

async fn status_error(response: reqwest::Response) -> MineruError {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    match serde_json::from_str::<ErrorEnvelope>(&text) {
        Ok(envelope) => MineruError::Api {
            code: envelope.error.code,
            message: envelope.error.message,
        },
        Err(_) => MineruError::UnexpectedStatus {
            status: status.as_u16(),
            body: text.chars().take(200).collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use bytes::Bytes;
    use httpmock::prelude::*;
    use secrecy::SecretString;

    use super::*;
    use crate::semantic::mineru::{MineruOcrMode, MineruTier};

    const PDF: &[u8] = b"%PDF-1.4 fake";

    /// A client that retries at once and allows `parse_timeout` to parse.
    fn client_with(url: &str, key: Option<&str>, parse_timeout: ParseTimeout) -> MineruClient {
        let config = MineruConfig {
            url: Url::parse(url).expect("mock URL"),
            api_key_env: None,
            tier: MineruTier::Flash,
            ocr_mode: MineruOcrMode::Auto,
            parse_timeout,
            poll_interval: Duration::from_millis(20),
            concurrency: 2,
        };
        let mut client = MineruClient::new(&config, key.map(|key| SecretString::from(key.to_owned()))).expect("client");
        client.retry_delay = Duration::from_millis(1);
        client
    }

    fn client_at(url: &str, key: Option<&str>) -> MineruClient {
        let five_seconds = Duration::from_secs(5);
        client_with(
            url,
            key,
            ParseTimeout {
                per_page: five_seconds,
                minimum: five_seconds,
            },
        )
    }

    fn client_for(server: &MockServer, key: Option<&str>) -> MineruClient {
        client_at(&server.base_url(), key)
    }

    fn task_with_headers(upload_url: &str, headers: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "task_id": "t1", "status": "waiting-file",
            "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "waiting-file",
                       "upload": {"url": upload_url, "headers": headers, "expires_at": 1797696338}}]
        })
    }

    fn task_json(upload_url: &str) -> serde_json::Value {
        task_with_headers(upload_url, serde_json::json!({"Content-Type": "application/octet-stream"}))
    }

    /// A task detail whose one file has `file`'s fields.
    fn status_json(status: &str, file: serde_json::Value) -> serde_json::Value {
        let mut detail = serde_json::json!({"file_id": "f1", "file_name": "a.pdf", "status": status, "bytes": 13});
        if let (Some(detail), Some(extra)) = (detail.as_object_mut(), file.as_object()) {
            detail.extend(extra.clone());
        }
        serde_json::json!({"task_id": "t1", "status": status, "created_at": "2026-12-19T15:05:38Z",
            "started_at": "2026-12-19T15:05:41Z", "finished_at": "2026-12-19T15:06:11Z",
            "output_formats": ["default"], "progress": {"completed": 0, "failed": 0, "total": 1},
            "files": [detail]})
    }

    fn done_json(result_url: &str) -> serde_json::Value {
        status_json(
            "completed",
            serde_json::json!({"result_url": result_url, "parse": {"tier": "flash", "duration_ms": 29819}}),
        )
    }

    async fn mock_create(server: &MockServer, body: serde_json::Value) {
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(body);
            })
            .await;
    }

    async fn mock_upload(server: &MockServer) {
        server
            .mock_async(|when, then| {
                when.method(PUT).path("/v1/tasks/t1/uploads/f1");
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "file_id": "f1", "status": "pending"}));
            })
            .await;
    }

    async fn mock_poll(server: &MockServer, body: serde_json::Value) -> httpmock::Mock<'_> {
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(body);
            })
            .await
    }

    async fn mock_content(server: &MockServer, body: &'static str) {
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/files/f1/content");
                then.status(200).header("content-type", "application/zip").body(body);
            })
            .await;
    }

    fn no_events(_: MineruEvent) {}

    #[tokio::test]
    async fn happy_path_with_relative_urls_sends_expected_requests() {
        let server = MockServer::start_async().await;
        let digest = hex::encode(Sha256::digest(PDF));
        let create = server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks").header("authorization", "Bearer secret").json_body(
                    serde_json::json!({
                        "files": [{"file_name": "a.pdf", "bytes": PDF.len(), "sha256sum": digest}],
                        "ocr_mode": "auto", "output_formats": ["default"], "page_range": "", "tier": "flash"
                    }),
                );
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path("/v1/tasks/t1/uploads/f1")
                    .header("content-type", "application/octet-stream")
                    .header("authorization", "Bearer secret")
                    .body(std::str::from_utf8(PDF).expect("ascii"));
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "file_id": "f1", "status": "pending"}));
            })
            .await;
        let poll = mock_poll(&server, done_json("/v1/files/f1/content")).await;
        let download = server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/files/f1/content").header("authorization", "Bearer secret");
                then.status(200).body("ZIPBYTES");
            })
            .await;
        let client = client_for(&server, Some("secret"));
        let zip = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect("extract");
        assert_eq!(zip, b"ZIPBYTES");
        for mock in [&create, &upload, &poll, &download] {
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn phases_are_reported_in_order_with_the_server_timing() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        let client = client_for(&server, None);
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&events);
        let handle = tokio::spawn(async move {
            let report = move |event| seen.lock().expect("events").push(event);
            client.extract("a.pdf", Bytes::from_static(PDF), 1, &report).await
        });
        // The file waits in MinerU's queue, then parses: each status is reported once. A new answer
        // is mocked before the old one is removed, which answers first while it exists.
        let mut previous = mock_poll(&server, status_json("pending", serde_json::json!({}))).await;
        for next in [status_json("running", serde_json::json!({})), done_json("http://ignored.invalid/elsewhere")] {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let poll = mock_poll(&server, next).await;
            previous.delete_async().await;
            previous = poll;
        }
        let error = handle.await.expect("join").expect_err("the result URL is unreachable");
        assert!(matches!(error, MineruError::Gone { .. }), "{error}");
        let span = (1_797_692_741.0, 1_797_692_771.0);
        assert_eq!(
            *events.lock().expect("events"),
            [
                MineruEvent::Uploading {
                    bytes: PDF.len() as u64
                },
                MineruEvent::Uploaded,
                MineruEvent::Queued,
                MineruEvent::Parsing,
                MineruEvent::Parsed {
                    took: Some(Duration::from_millis(29819)),
                    span: Some(span),
                },
            ]
        );
    }

    #[tokio::test]
    async fn the_download_reports_its_announced_and_received_size() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        mock_poll(&server, done_json("/v1/files/f1/content")).await;
        mock_content(&server, "ZIP").await;
        let client = client_for(&server, None);
        let events = Mutex::new(Vec::new());
        let report = |event| events.lock().expect("events").push(event);
        client.extract("a.pdf", Bytes::from_static(PDF), 1, &report).await.expect("extract");
        let events = events.into_inner().expect("events");
        assert_eq!(
            events[events.len() - 2..],
            [
                MineruEvent::Downloading {
                    bytes: Some(3)
                },
                MineruEvent::Downloaded {
                    bytes: 3
                }
            ]
        );
    }

    #[tokio::test]
    async fn skips_upload_when_the_server_already_has_the_file() {
        let server = MockServer::start_async().await;
        mock_create(
            &server,
            serde_json::json!({"task_id": "t1", "status": "pending",
                "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "pending"}]}),
        )
        .await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(200);
            })
            .await;
        mock_poll(&server, done_json("/v1/files/f1/content")).await;
        mock_content(&server, "Z").await;
        let client = client_for(&server, None);
        assert_eq!(client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect("extract"), b"Z");
        assert_eq!(upload.calls_async().await, 0);
    }

    #[tokio::test]
    async fn polls_back_off_while_the_status_stays_the_same() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        let running = mock_poll(&server, status_json("running", serde_json::json!({}))).await;
        let client = client_for(&server, None);
        let handle = tokio::spawn(async move { client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await });
        tokio::time::sleep(Duration::from_millis(600)).await;
        // Every 20 ms would be 30 polls; growing by half each time, it is about seven.
        let polls = running.calls_async().await;
        assert!((3..=10).contains(&polls), "{polls} polls");
        mock_content(&server, "Z").await;
        mock_poll(&server, done_json("/v1/files/f1/content")).await;
        running.delete_async().await;
        assert_eq!(handle.await.expect("join").expect("extract"), b"Z");
    }

    #[tokio::test]
    async fn per_file_error_fails_even_on_http_200() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        mock_poll(
            &server,
            status_json("failed", serde_json::json!({"error": {"code": "parse_failed", "message": "bad pdf"}})),
        )
        .await;
        let client = client_for(&server, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("fails");
        assert!(matches!(&error, MineruError::FileFailed { code, .. } if code == "parse_failed"), "{error}");
        assert!(error.to_string().contains("bad pdf"));
    }

    #[tokio::test]
    async fn the_servers_own_timeout_is_told_apart() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        mock_poll(
            &server,
            status_json(
                "failed",
                serde_json::json!({"error": {"code": "task_timeout", "message": "Task execution timed out"}}),
            ),
        )
        .await;
        let client = client_for(&server, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("fails");
        assert!(matches!(error, MineruError::ServerTimeout), "{error}");
    }

    #[tokio::test]
    async fn canceled_file_without_error_object_fails() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        mock_poll(&server, status_json("canceled", serde_json::json!({}))).await;
        let client = client_for(&server, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("fails");
        assert!(error.to_string().contains("canceled"), "{error}");
    }

    #[tokio::test]
    async fn error_envelope_is_mapped_with_code_and_message() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(410)
                    .json_body(serde_json::json!({"error": {"code": "upload_expired", "message": "link expired"}}));
            })
            .await;
        let client = client_for(&server, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("fails");
        let message = error.to_string();
        assert!(message.contains("upload_expired") && message.contains("link expired"), "{message}");
    }

    #[tokio::test]
    async fn non_envelope_errors_report_status() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(502).body("bad gateway");
            })
            .await;
        let client = client_for(&server, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("fails");
        assert!(
            matches!(
                error,
                MineruError::UnexpectedStatus {
                    status: 502,
                    ..
                }
            ),
            "{error}"
        );
    }

    #[tokio::test]
    async fn the_parse_deadline_runs_only_while_parsing_and_scales_with_the_pages() {
        let server = MockServer::start_async().await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        let cancel = server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks/t1/cancel");
                then.status(500);
            })
            .await;
        let pending = mock_poll(&server, status_json("pending", serde_json::json!({}))).await;
        // Three pages at 100 ms each: 300 ms, above the 50 ms minimum.
        let client = client_with(
            &server.base_url(),
            None,
            ParseTimeout {
                per_page: Duration::from_millis(100),
                minimum: Duration::from_millis(50),
            },
        );
        let handle = tokio::spawn(async move { client.extract("a.pdf", Bytes::from_static(PDF), 3, &no_events).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!handle.is_finished(), "queueing counted against the deadline");
        let _running = mock_poll(&server, status_json("running", serde_json::json!({}))).await;
        pending.delete_async().await;
        let running_since = std::time::Instant::now();
        let error = handle.await.expect("join").expect_err("times out");
        let ran = running_since.elapsed();
        assert!(matches!(error, MineruError::Timeout(limit) if limit == Duration::from_millis(300)), "{error}");
        assert!(ran >= Duration::from_millis(300), "timed out after {ran:?} of parsing");
        cancel.assert_async().await;
    }

    /// A server on its own port that answers its connections in turn with `answers` (the last one
    /// repeats) once it has read the request head; `None` hangs up without an answer. Returns its
    /// URL and the connections it has taken.
    async fn raw_server(answers: Vec<Option<&'static str>>) -> (String, Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let connections = Arc::new(AtomicUsize::new(0));
        let taken = Arc::clone(&connections);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let turn = taken.fetch_add(1, Ordering::SeqCst);
                let answer = answers[turn.min(answers.len() - 1)];
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buffer = [0; 1024];
                    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => head.extend_from_slice(&buffer[..read]),
                        }
                    }
                    if let Some(answer) = answer {
                        stream.write_all(answer.as_bytes()).await.expect("answer");
                    }
                });
            }
        });
        (url, connections)
    }

    #[tokio::test]
    async fn a_server_that_stops_answering_ends_the_run() {
        let (url, connections) = raw_server(vec![None]).await;
        let client = client_at(&url, None);
        let error = client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("gone");
        assert!(matches!(error, MineruError::Gone { .. }), "{error}");
        assert!(error.to_string().contains(&url), "{error}");
        let tried = connections.load(Ordering::SeqCst);
        assert_eq!(tried, MAX_FAILURES as usize);
        // The next document fails at once, without asking the server again.
        let next = client.extract("b.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect_err("gone");
        assert!(matches!(next, MineruError::Gone { .. }), "{next}");
        assert_eq!(connections.load(Ordering::SeqCst), tried);
    }

    #[tokio::test]
    async fn any_answer_resets_the_count_of_requests_without_one() {
        let (url, _) = raw_server(vec![None]).await;
        let client = client_at(&url, None);
        let no_answer =
            || async { Err::<(), _>(MineruError::from(client.plain.get(&url).send().await.expect_err("hung up"))) };
        // One request short of the limit, then an answer, twice: more failures than the limit in
        // all, but never that many in a row.
        for _ in 0..2 {
            let mut left = MAX_FAILURES - 1;
            let attempt = || {
                let answered = left == 0;
                left = left.saturating_sub(1);
                async move {
                    if answered {
                        Ok(())
                    } else {
                        no_answer().await
                    }
                }
            };
            client.retrying(attempt).await.expect("answered");
        }
        let error = client.retrying(no_answer).await.expect_err("gone");
        assert!(matches!(error, MineruError::Gone { .. }), "{error}");
    }

    #[tokio::test]
    async fn a_download_cut_off_is_retried_from_the_beginning() {
        let server = MockServer::start_async().await;
        let (storage, connections) = raw_server(vec![
            Some("HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\nZI"),
            Some("HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\nZIP"),
        ])
        .await;
        mock_create(&server, task_json("/v1/tasks/t1/uploads/f1")).await;
        mock_upload(&server).await;
        mock_poll(&server, done_json(&format!("{storage}/results/f1.zip"))).await;
        let client = client_for(&server, None);
        assert_eq!(client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect("extract"), b"ZIP");
        assert_eq!(connections.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn api_key_is_not_sent_to_other_origins_and_absolute_urls_work() {
        let server = MockServer::start_async().await;
        let storage = MockServer::start_async().await;
        let upload_url = storage.url("/bucket/f1");
        let result_url = storage.url("/results/f1.zip");
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks").header("authorization", "Bearer secret");
                then.status(202)
                    .json_body(task_with_headers(&upload_url, serde_json::json!({"x-upload-token": "tok"})));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1").header("authorization", "Bearer secret");
                then.status(200).json_body(done_json(&result_url));
            })
            .await;
        let upload = storage
            .mock_async(|when, then| {
                when.method(PUT).path("/bucket/f1").header("x-upload-token", "tok").header_missing("authorization");
                then.status(200);
            })
            .await;
        let download = storage
            .mock_async(|when, then| {
                when.method(GET).path("/results/f1.zip").header_missing("authorization");
                then.status(200).body("ZIP");
            })
            .await;
        let client = client_for(&server, Some("secret"));
        assert_eq!(client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect("extract"), b"ZIP");
        upload.assert_async().await;
        download.assert_async().await;
    }

    #[tokio::test]
    async fn an_upload_with_its_own_headers_keeps_them_on_the_same_origin() {
        let server = MockServer::start_async().await;
        mock_create(
            &server,
            task_with_headers("/v1/tasks/t1/uploads/f1", serde_json::json!({"x-upload-token": "tok"})),
        )
        .await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path("/v1/tasks/t1/uploads/f1")
                    .header("x-upload-token", "tok")
                    .header("authorization", "Bearer secret");
                then.status(200);
            })
            .await;
        mock_poll(&server, done_json("/v1/files/f1/content")).await;
        mock_content(&server, "Z").await;
        let client = client_for(&server, Some("secret"));
        client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.expect("extract");
        upload.assert_async().await;
    }

    #[test]
    fn server_urls_are_routed_by_origin_and_path() {
        let client = client_at("http://mineru.local:8000/api", None);
        assert_eq!(
            client.route("http://mineru.local:8000/api/v1/tasks/t1/uploads/f1").expect("route"),
            Route::Upload {
                task_id: "t1".into(),
                file_id: "f1".into()
            }
        );
        assert_eq!(
            client.route("v1/files/f1/content").expect("route"),
            Route::Content {
                file_id: "f1".into()
            }
        );
        // Outside the configured path or on another origin, the request is written by hand.
        for url in ["/v1/files/f1/content", "http://storage.local/api/v1/files/f1/content"] {
            assert!(matches!(client.route(url).expect("route"), Route::Other(_)), "{url}");
        }
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let server = MockServer::start_async().await;
        let other = MockServer::start_async().await;
        let target = other.url("/stolen");
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(307).header("location", target);
            })
            .await;
        let sink = other
            .mock_async(|when, then| {
                when.path("/stolen");
                then.status(200);
            })
            .await;
        let client = client_for(&server, Some("secret"));
        assert!(client.extract("a.pdf", Bytes::from_static(PDF), 1, &no_events).await.is_err());
        sink.assert_calls_async(0).await;
    }

    #[tokio::test]
    async fn health_requires_status_ok() {
        let server = MockServer::start_async().await;
        let ok = server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/health");
                then.status(200).json_body(serde_json::json!({"status": "ok", "version": "4.4.6"}));
            })
            .await;
        let client = client_for(&server, None);
        client.health().await.expect("healthy");
        ok.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/health");
                then.status(200).json_body(serde_json::json!({"status": "starting", "version": "4.4.6"}));
            })
            .await;
        let error = client.health().await.expect_err("not ok");
        assert!(error.to_string().contains(&server.base_url()), "{error}");
    }

    #[tokio::test]
    async fn health_failure_names_the_url() {
        let server = MockServer::start_async().await;
        let client = client_for(&server, None);
        drop(server);
        let error = client.health().await.expect_err("unreachable");
        assert!(matches!(error, MineruError::Health { .. }), "{error}");
    }
}
