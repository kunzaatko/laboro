//! HTTP client for the MinerU 4.x `/v1/tasks` API.
//!
//! One PDF per task: create, upload, poll, download. The optional bearer key is
//! sent only to the configured server origin and redirects are never followed,
//! so the key cannot leak to another host.

use std::time::Duration;

use bytes::Bytes;
use reqwest::{Method, RequestBuilder, Url};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::MineruConfig;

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
    #[error("MinerU did not finish within {0:?}; the task was cancelled")]
    Timeout(Duration),
    #[error("unexpected MinerU response: {0}")]
    Protocol(String),
}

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

#[derive(Debug, Deserialize)]
struct Health {
    status: String,
}

#[derive(Debug, Deserialize)]
struct Task {
    task_id: String,
    #[serde(default)]
    files: Vec<TaskFile>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
struct TaskFile {
    status: String,
    #[serde(default)]
    upload: Option<Upload>,
    #[serde(default)]
    result_url: Option<String>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
struct Upload {
    url: String,
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
}

pub(crate) struct MineruClient {
    http: reqwest::Client,
    base: Url,
    api_key: Option<SecretString>,
    tier: &'static str,
    ocr_mode: &'static str,
    timeout: Duration,
    poll_interval: Duration,
}

impl MineruClient {
    pub(crate) fn new(config: &MineruConfig, api_key: Option<SecretString>) -> Result<Self, MineruError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            http,
            base: config.url.clone(),
            api_key,
            tier: config.tier.as_str(),
            ocr_mode: config.ocr_mode.as_str(),
            timeout: config.timeout,
            poll_interval: config.poll_interval,
        })
    }

    /// Checks `GET /v1/health` for `status: "ok"`.
    pub(crate) async fn health(&self) -> Result<(), MineruError> {
        let url = self.endpoint("v1/health")?;
        let unusable = |detail: String| MineruError::Health {
            url: self.base.to_string(),
            detail,
        };
        let response = self
            .http
            .get(url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| unusable(error.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(unusable(format!("HTTP {}", response.status().as_u16())));
        }
        match response.json::<Health>().await {
            Ok(health) if health.status == "ok" => Ok(()),
            Ok(health) => Err(unusable(format!("status is {:?}, expected \"ok\"", health.status))),
            Err(error) => Err(unusable(format!("unreadable health response: {}", error.without_url()))),
        }
    }

    /// Parses one PDF and returns the server's result ZIP unchanged. `running` is called on every
    /// status poll that finds the file parsing (status `running`, past the server's queue); the
    /// status reports no finer progress than that.
    pub(crate) async fn extract(
        &self,
        file_name: &str,
        pdf: Bytes,
        running: &(dyn Fn() + Sync),
    ) -> Result<Vec<u8>, MineruError> {
        let deadline = Instant::now() + self.timeout;
        let task = self.create_task(file_name, &pdf).await?;
        let work = async {
            self.upload(&task, pdf).await?;
            let result_url = self.wait(&task.task_id, running).await?;
            self.download(&result_url).await
        };
        match tokio::time::timeout_at(deadline, work).await {
            Ok(result) => result,
            Err(_) => {
                self.cancel(&task.task_id).await;
                Err(MineruError::Timeout(self.timeout))
            }
        }
    }

    fn endpoint(&self, path: &str) -> Result<Url, MineruError> {
        let mut base = self.base.clone();
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }
        base.join(path).map_err(|error| MineruError::Protocol(format!("invalid endpoint {path}: {error}")))
    }

    /// Resolves a server-provided URL (relative or absolute) against the base.
    fn resolve(&self, url: &str) -> Result<Url, MineruError> {
        self.base.join(url).map_err(|error| MineruError::Protocol(format!("invalid URL {url:?}: {error}")))
    }

    fn same_origin(&self, url: &Url) -> bool {
        url.origin() == self.base.origin()
    }

    /// A request carrying the bearer key only when it targets the configured origin.
    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let authorize = self.same_origin(&url);
        let builder = self.http.request(method, url).timeout(self.timeout);
        match (&self.api_key, authorize) {
            (Some(key), true) => builder.bearer_auth(key.expose_secret()),
            _ => builder,
        }
    }

    async fn create_task(&self, file_name: &str, pdf: &[u8]) -> Result<Task, MineruError> {
        let body = serde_json::json!({
            "files": [{
                "file_name": file_name,
                "bytes": pdf.len(),
                "sha256sum": hex::encode(Sha256::digest(pdf)),
            }],
            "ocr_mode": self.ocr_mode,
            "output_formats": ["default"],
            "tier": self.tier,
        });
        let response = self.request(Method::POST, self.endpoint("v1/tasks")?).json(&body).send().await?;
        let task: Task = parse_json(response).await?;
        if let Some(error) = task.error {
            return Err(MineruError::Api {
                code: error.code,
                message: error.message,
            });
        }
        Ok(task)
    }

    /// Uploads the bytes when the server asks for them. A server that already holds a file with
    /// the same `sha256sum` starts the task without an upload step.
    async fn upload(&self, task: &Task, pdf: Bytes) -> Result<(), MineruError> {
        let file = task.files.first().ok_or_else(|| MineruError::Protocol("task response has no files".to_owned()))?;
        let Some(upload) = file.upload.as_ref() else {
            if file.status == "waiting-file" {
                return Err(MineruError::Protocol("task response has no upload instructions".to_owned()));
            }
            return Ok(());
        };
        let url = self.resolve(&upload.url)?;
        let mut request = self.request(Method::PUT, url);
        for (name, value) in &upload.headers {
            request = request.header(name, value);
        }
        let response = request.body(pdf).send().await?;
        ensure_success(response).await.map(drop)
    }

    /// Polls until the file is final, calling `running` while it parses; returns its result URL.
    async fn wait(&self, task_id: &str, running: &(dyn Fn() + Sync)) -> Result<String, MineruError> {
        let url = self.endpoint(&format!("v1/tasks/{task_id}"))?;
        loop {
            // The server can reset idle keep-alive connections while its models run; transport
            // errors are transient here and retried until the caller's deadline cancels the wait.
            let response = match self.request(Method::GET, url.clone()).send().await {
                Ok(response) => response,
                Err(error) if error.is_connect() || error.is_request() || error.is_timeout() => {
                    tracing::debug!(%error, "MinerU poll failed; retrying");
                    tokio::time::sleep(self.poll_interval).await;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let task: Task = parse_json(response).await?;
            if let Some(error) = task.error {
                return Err(MineruError::Api {
                    code: error.code,
                    message: error.message,
                });
            }
            let file = task
                .files
                .into_iter()
                .next()
                .ok_or_else(|| MineruError::Protocol("task status has no files".to_owned()))?;
            if let Some(error) = file.error {
                return Err(MineruError::FileFailed {
                    code: error.code,
                    message: error.message,
                });
            }
            match file.status.as_str() {
                "completed" => {
                    return file
                        .result_url
                        .ok_or_else(|| MineruError::Protocol("completed file has no result_url".to_owned()));
                }
                status @ ("failed" | "canceled") => {
                    return Err(MineruError::FileFailed {
                        code: status.to_owned(),
                        message: format!("file ended with status {status}"),
                    });
                }
                "running" => {
                    running();
                    tokio::time::sleep(self.poll_interval).await;
                }
                _ => tokio::time::sleep(self.poll_interval).await,
            }
        }
    }

    async fn download(&self, result_url: &str) -> Result<Vec<u8>, MineruError> {
        let response = self.request(Method::GET, self.resolve(result_url)?).send().await?;
        Ok(ensure_success(response).await?.bytes().await?.to_vec())
    }

    /// Best-effort cancellation; failures are ignored.
    async fn cancel(&self, task_id: &str) {
        if let Ok(url) = self.endpoint(&format!("v1/tasks/{task_id}/cancel")) {
            let _ = self.request(Method::POST, url).timeout(Duration::from_secs(10)).send().await;
        }
    }
}

async fn parse_json<T: for<'de> Deserialize<'de>>(response: reqwest::Response) -> Result<T, MineruError> {
    let response = ensure_success(response).await?;
    let bytes = response.bytes().await?;
    serde_json::from_slice(&bytes).map_err(|error| MineruError::Protocol(error.to_string()))
}

/// Maps non-success statuses to the server's error envelope when present.
async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response, MineruError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let text = response.text().await.unwrap_or_default();
    Err(match serde_json::from_str::<ErrorEnvelope>(&text) {
        Ok(envelope) => MineruError::Api {
            code: envelope.error.code,
            message: envelope.error.message,
        },
        Err(_) => MineruError::UnexpectedStatus {
            status: status.as_u16(),
            body: text.chars().take(200).collect(),
        },
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;
    use httpmock::prelude::*;
    use secrecy::SecretString;

    use super::*;
    use crate::semantic::mineru::{MineruOcrMode, MineruTier};

    const PDF: &[u8] = b"%PDF-1.4 fake";

    fn client_for(server: &MockServer, key: Option<&str>, timeout: Duration) -> MineruClient {
        let config = MineruConfig {
            url: Url::parse(&server.base_url()).expect("mock URL"),
            api_key_env: None,
            tier: MineruTier::Flash,
            ocr_mode: MineruOcrMode::Auto,
            timeout,
            poll_interval: Duration::from_millis(20),
            concurrency: 2,
        };
        MineruClient::new(&config, key.map(|key| SecretString::from(key.to_owned()))).expect("client")
    }

    fn task_json(upload_url: &str) -> serde_json::Value {
        serde_json::json!({
            "task_id": "t1", "status": "waiting-file",
            "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "waiting-file",
                       "upload": {"url": upload_url, "headers": {"x-upload-token": "tok"}}}]
        })
    }

    fn done_json(result_url: &str) -> serde_json::Value {
        serde_json::json!({"task_id": "t1", "status": "completed",
            "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "completed", "result_url": result_url}]})
    }

    #[tokio::test]
    async fn happy_path_with_relative_urls_sends_expected_requests() {
        let server = MockServer::start_async().await;
        let digest = hex::encode(Sha256::digest(PDF));
        let create = server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks").header("authorization", "Bearer secret").json_body(
                    serde_json::json!({
                        "files": [{"file_name": "a.pdf", "bytes": PDF.len(), "sha256sum": digest}],
                        "ocr_mode": "auto", "output_formats": ["default"], "tier": "flash"
                    }),
                );
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT)
                    .path("/v1/tasks/t1/uploads/f1")
                    .header("x-upload-token", "tok")
                    .header("authorization", "Bearer secret")
                    .body(std::str::from_utf8(PDF).expect("ascii"));
                then.status(204);
            })
            .await;
        let poll = server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(done_json("/v1/files/f1/content"));
            })
            .await;
        let download = server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/files/f1/content").header("authorization", "Bearer secret");
                then.status(200).body("ZIPBYTES");
            })
            .await;
        let client = client_for(&server, Some("secret"), Duration::from_secs(5));
        let zip = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect("extract");
        assert_eq!(zip, b"ZIPBYTES");
        for mock in [&create, &upload, &poll, &download] {
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn skips_upload_when_the_server_already_has_the_file() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(serde_json::json!({"task_id": "t1", "status": "pending",
                    "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "pending"}]}));
            })
            .await;
        let upload = server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(200);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(done_json("/v1/files/f1/content"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/files/f1/content");
                then.status(200).body("Z");
            })
            .await;
        let client = client_for(&server, None, Duration::from_secs(5));
        assert_eq!(client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect("extract"), b"Z");
        assert_eq!(upload.calls_async().await, 0);
    }

    #[tokio::test]
    async fn polls_until_completed() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(PUT).path("/v1/tasks/t1/uploads/f1");
                then.status(200);
            })
            .await;
        let running = server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "status": "running",
                    "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "running"}]}));
            })
            .await;
        let client = client_for(&server, None, Duration::from_secs(5));
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&polls);
        let handle = tokio::spawn(async move {
            let running = || {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            };
            client.extract("a.pdf", Bytes::from_static(PDF), &running).await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        running.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(done_json("/v1/files/f1/content"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/files/f1/content");
                then.status(200).body("Z");
            })
            .await;
        assert_eq!(handle.await.expect("join").expect("extract"), b"Z");
        assert!(polls.load(std::sync::atomic::Ordering::Relaxed) > 0, "the running file was reported");
    }

    #[tokio::test]
    async fn per_file_error_fails_even_on_http_200() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(200);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "status": "failed",
                    "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "failed",
                               "error": {"code": "parse_failed", "message": "bad pdf"}}]}));
            })
            .await;
        let client = client_for(&server, None, Duration::from_secs(5));
        let error = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect_err("fails");
        assert!(matches!(&error, MineruError::FileFailed { code, .. } if code == "parse_failed"), "{error}");
        assert!(error.to_string().contains("bad pdf"));
    }

    #[tokio::test]
    async fn canceled_file_without_error_object_fails() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(200);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "status": "canceled",
                    "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "canceled"}]}));
            })
            .await;
        let client = client_for(&server, None, Duration::from_secs(5));
        let error = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect_err("fails");
        assert!(error.to_string().contains("canceled"), "{error}");
    }

    #[tokio::test]
    async fn error_envelope_is_mapped_with_code_and_message() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(410)
                    .json_body(serde_json::json!({"error": {"code": "upload_expired", "message": "link expired"}}));
            })
            .await;
        let client = client_for(&server, None, Duration::from_secs(5));
        let error = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect_err("fails");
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
        let client = client_for(&server, None, Duration::from_secs(5));
        let error = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect_err("fails");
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
    async fn deadline_cancels_the_task_and_reports_timeout() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks");
                then.status(202).json_body(task_json("/v1/tasks/t1/uploads/f1"));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(PUT);
                then.status(200);
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/tasks/t1");
                then.status(200).json_body(serde_json::json!({"task_id": "t1", "status": "running",
                    "files": [{"file_id": "f1", "file_name": "a.pdf", "status": "running"}]}));
            })
            .await;
        let cancel = server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/tasks/t1/cancel");
                then.status(500);
            })
            .await;
        let client = client_for(&server, None, Duration::from_millis(300));
        let error = client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect_err("times out");
        assert!(matches!(error, MineruError::Timeout(_)), "{error}");
        cancel.assert_async().await;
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
                then.status(202).json_body(task_json(&upload_url));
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
        let client = client_for(&server, Some("secret"), Duration::from_secs(5));
        assert_eq!(client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.expect("extract"), b"ZIP");
        upload.assert_async().await;
        download.assert_async().await;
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
        let client = client_for(&server, Some("secret"), Duration::from_secs(5));
        assert!(client.extract("a.pdf", Bytes::from_static(PDF), &|| {}).await.is_err());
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
        let client = client_for(&server, None, Duration::from_secs(5));
        client.health().await.expect("healthy");
        ok.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/v1/health");
                then.status(200).json_body(serde_json::json!({"status": "starting"}));
            })
            .await;
        let error = client.health().await.expect_err("not ok");
        assert!(error.to_string().contains(&server.base_url()), "{error}");
    }

    #[tokio::test]
    async fn health_failure_names_the_url() {
        let server = MockServer::start_async().await;
        let client = client_for(&server, None, Duration::from_secs(5));
        drop(server);
        let error = client.health().await.expect_err("unreachable");
        assert!(matches!(error, MineruError::Health { .. }), "{error}");
    }
}
