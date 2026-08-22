//! Manual bounded MinerU HTTP client (task 1.4).
//!
//! Provider-local client for exactly `POST /file_parse`, `POST /tasks`,
//! `GET /tasks/{task_id}`, and `GET /tasks/{task_id}/result`. MinerU's OpenAPI
//! declares these success bodies as untyped, so this client constructs requests
//! explicitly and validates response envelopes before handing parsed artifacts
//! to the MinerU document parser. It deliberately does NOT use Progenitor or the
//! incomplete OpenAPI success schema.
//!
//! Async lives here and on the sibling transport boundary; the domain core stays
//! synchronous.

use std::time::Duration;

use reqwest::StatusCode;

/// A manual HTTP client bound to one MinerU base URL.
///
/// `reqwest::Client` is cheap to clone (shared connection pool), so callers can
/// hold clonable `MineruClient` values across the transport surface.
#[derive(Clone)]
pub(crate) struct MineruClient {
    client: reqwest::Client,
    base_url: String,
}

/// Structured error produced by the manual MinerU client.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruError {
    /// Transport-level request failure.
    #[error("MinerU HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    /// Non-2xx HTTP response, with a bounded status line.
    #[error("MinerU returned HTTP status {status}: {body}")]
    HttpStatus {
        status: StatusCode,
        body: String,
    },
    /// Application-level error envelope (`code != 0`).
    #[error("MinerU application error {code}: {message}")]
    Api {
        code: i32,
        message: String,
    },
    /// Response body could not be decoded as the expected envelope.
    #[error("invalid MinerU response: {0}")]
    Decode(#[from] serde_json::Error),
    /// Response parsed but was missing a required field or failed validation.
    #[error("invalid MinerU response: {0}")]
    InvalidResponse(&'static str),
}

/// A MinerU `content_list_v2` payload: the ordered, page-aware, bbox-bearing
/// element list that constructs a [`crate::semantic::extraction::mineru::MineruDocument`].
pub(crate) type ContentListV2 = Vec<Vec<crate::semantic::extraction::mineru::generated::ContentListV2SchemaElement>>;

/// Generic MinerU application envelope: `code == 0` means success and `data`
/// carries the typed payload.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct CodeEnvelope<T> {
    pub(crate) code: i32,
    #[serde(default)]
    pub(crate) msg: Option<String>,
    pub(crate) data: Option<T>,
}

/// Result of `POST /tasks`.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct TaskCreated {
    pub(crate) task_id: String,
}

/// Result of `GET /tasks/{task_id}`.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct TaskStatus {
    pub(crate) state: String,
}

/// Result of `GET /tasks/{task_id}/result`: the parsed `content_list_v2` payload
/// from a completed task.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct TaskResult {
    #[serde(default)]
    pub(crate) content_list: Option<ContentListV2>,
}

impl MineruClient {
    /// Create a client for the given base URL (e.g. `http://127.0.0.1:8000/`).
    pub(crate) fn new(base_url: impl Into<String>, request_timeout: Duration) -> Result<Self, MineruError> {
        let client = reqwest::Client::builder().timeout(request_timeout).build()?;
        Ok(Self {
            client,
            base_url: base_url.into(),
        })
    }

    /// POST `/file_parse` — synchronous short-document parse.
    pub(crate) async fn file_parse(&self, payload: &serde_json::Value) -> Result<ContentListV2, MineruError> {
        let url = format!("{}/file_parse", self.base_url.trim_end_matches('/'));
        self.send_json(self.client.post(&url).json(payload)).await
    }

    /// POST `/tasks` — start an asynchronous task.
    pub(crate) async fn create_task(&self, payload: &serde_json::Value) -> Result<TaskCreated, MineruError> {
        let url = format!("{}/tasks", self.base_url.trim_end_matches('/'));
        self.send_json(self.client.post(&url).json(payload)).await
    }

    /// GET `/tasks/{task_id}` — poll task state.
    pub(crate) async fn task_status(&self, task_id: &str) -> Result<TaskStatus, MineruError> {
        let url = format!("{}/tasks/{}", self.base_url.trim_end_matches('/'), task_id);
        self.send_json(self.client.get(&url)).await
    }

    /// GET `/tasks/{task_id}/result` — retrieve a completed task's parsed result.
    pub(crate) async fn task_result(&self, task_id: &str) -> Result<ContentListV2, MineruError> {
        let url = format!("{}/tasks/{}/result", self.base_url.trim_end_matches('/'), task_id);
        let result: TaskResult = self.send_json(self.client.get(&url)).await?;
        result.content_list.ok_or(MineruError::InvalidResponse("missing content_list"))
    }

    /// Send a request, validate the HTTP status and application `code`, and
    /// decode the typed envelope.
    async fn send_json<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, MineruError> {
        let response = request.send().await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            // Keep a bounded excerpt for diagnostics.
            let excerpt: String = body.chars().take(256).collect();
            return Err(MineruError::HttpStatus {
                status,
                body: excerpt,
            });
        }
        let envelope: CodeEnvelope<T> = serde_json::from_str(&body)?;
        if envelope.code != 0 {
            return Err(MineruError::Api {
                code: envelope.code,
                message: envelope.msg.unwrap_or_default(),
            });
        }
        envelope.data.ok_or(MineruError::InvalidResponse("missing data"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::Method::{GET, POST};
    use httpmock::MockServer;

    fn test_client(server: &MockServer) -> MineruClient {
        MineruClient::new(server.base_url(), Duration::from_secs(5)).unwrap()
    }

    #[tokio::test]
    async fn file_parse_validates_envelope_and_returns_data() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/file_parse");
            then.status(200).json_body(serde_json::json!({
                "code": 0,
                "data": [[{ "type": "paragraph", "bbox": [0, 0, 100, 20], "content": { "paragraph_content": [{ "type": "text", "content": "hello" }] } }]]
            }));
        });
        let client = test_client(&server);
        let data = client.file_parse(&serde_json::json!({ "pdf": "bytes" })).await.unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0][0].parts().1.kind(), "paragraph");
    }

    #[tokio::test]
    async fn api_with_nonzero_code_is_rejected() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/file_parse");
            then.status(200).json_body(serde_json::json!({ "code": 1, "msg": "boom" }));
        });
        let client = test_client(&server);
        let err = client.file_parse(&serde_json::json!({})).await.unwrap_err();
        match err {
            MineruError::Api {
                code,
                ..
            } => assert_eq!(code, 1),
            other => panic!("expected Api error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn task_roundtrip_polls_status_then_result() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/tasks");
            then.status(200).json_body(serde_json::json!({ "code": 0, "data": { "task_id": "t1" } }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/tasks/t1");
            then.status(200).json_body(serde_json::json!({ "code": 0, "data": { "state": "done" } }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/tasks/t1/result");
            then.status(200).json_body(serde_json::json!({
                "code": 0,
                "data": { "content_list": [[{ "type": "title", "bbox": [], "content": { "level": 1, "title_content": [] } }]] }
            }));
        });
        let client = test_client(&server);
        let created = client.create_task(&serde_json::json!({})).await.unwrap();
        assert_eq!(created.task_id, "t1");
        assert_eq!(client.task_status("t1").await.unwrap().state, "done");
        let result = client.task_result("t1").await.unwrap();
        assert_eq!(result.len(), 1);
    }

    #[tokio::test]
    async fn http_error_is_surfaced_as_status() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/tasks/x");
            then.status(500).body("internal error");
        });
        let client = test_client(&server);
        let err = client.task_status("x").await.unwrap_err();
        match err {
            MineruError::HttpStatus {
                status,
                ..
            } => assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR),
            other => panic!("expected HttpStatus, got {other:?}"),
        }
    }
}
