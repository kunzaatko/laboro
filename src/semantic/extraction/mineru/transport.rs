//! MinerU transport abstraction (task 2.8).
//!
//! Both synchronous (`/file_parse`) and asynchronous (`/tasks` → poll →
//! `/result`) transport modes normalize to the same
//! [`ExtractionResult<MineruDocument>`] domain output. Async lives here at the
//! integration boundary; the domain core (chunking, provenance, materialization)
//! stays synchronous and never sees the transport or HTTP.

use std::time::Duration;

use crate::semantic::extraction::mineru::client::{ContentListV2, MineruClient, MineruError};
use crate::semantic::extraction::mineru::{MineruArtifactBundle, MineruDocument};
use crate::semantic::extraction::{ExtractionId, ExtractionResult};

/// The selected MinerU transport mode, chosen by whole-pipeline configuration.
///
/// `FileParse` uses the short-document synchronous endpoint; `Task` uses the
/// long-running/artifact-oriented task flow. Both produce the same domain
/// [`ExtractionResult<MineruDocument>`], so downstream chunking and
/// materialization are transport-agnostic.
#[derive(Clone)]
pub(crate) enum MineruTransport {
    /// Short-document synchronous `POST /file_parse`.
    FileParse(MineruClient),
    /// Long-running artifact-oriented `POST /tasks` → poll → `/result`.
    Task(MineruClient),
}

/// Deadline for a single asynchronous task to reach a terminal state.
///
/// Independent of HTTP request timeout; bounds the total task poll.
const TASK_POLL_DEADLINE: Duration = Duration::from_secs(300);

impl MineruTransport {
    /// Extract structured content from the supplied file payload, returning the
    /// normalized [`ExtractionResult<MineruDocument>`] regardless of transport.
    pub(crate) async fn extract(
        &self,
        document_id: &str,
        payload: &serde_json::Value,
    ) -> Result<ExtractionResult<MineruDocument>, MineruError> {
        let pages: ContentListV2 = match self {
            Self::FileParse(client) => client.file_parse(payload).await?,
            Self::Task(client) => {
                let created = client.create_task(payload).await?;
                let status = poll_until_done(client, &created.task_id).await?;
                let _ = status;
                client.task_result(&created.task_id).await?
            }
        };
        let document = MineruDocument::from_content_list(document_id, pages);
        // Phase 2 obtains the parsed content and returns it in the document; the
        // provider ZIP/native artifact bundle (ZIP, middle.json, Markdown) is not
        // fetched by the client yet and is retained/cached in Phase 3 (task 3.3),
        // so the bundle starts empty here.
        let bundle = MineruArtifactBundle::new(document_id, Default::default());
        Ok(ExtractionResult {
            id: ExtractionId::new(document_id),
            bundle: Box::new(bundle),
            document,
        })
    }
}

/// Poll an asynchronous task until it reaches a terminal state.
async fn poll_until_done(
    client: &MineruClient,
    task_id: &str,
) -> Result<crate::semantic::extraction::mineru::client::TaskStatus, MineruError> {
    use tokio::time;
    let deadline = time::Instant::now() + TASK_POLL_DEADLINE;
    let mut delay = Duration::from_millis(250);
    loop {
        if time::Instant::now() >= deadline {
            return Err(MineruError::InvalidResponse("task polling timed out"));
        }
        let status = client.task_status(task_id).await?;
        match status.state.as_str() {
            "done" | "success" => return Ok(status),
            "failed" | "error" => return Err(MineruError::InvalidResponse("MinerU task failed")),
            _ => {}
        }
        time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(5));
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
    async fn sync_transport_normalizes_to_document() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/file_parse");
            then.status(200).json_body(serde_json::json!({
                "code": 0,
                "data": [[{ "type": "paragraph", "bbox": [0, 0, 10, 10], "content": { "paragraph_content": [{ "type": "text", "content": "hi" }] } }]]
            }));
        });
        let transport = MineruTransport::FileParse(test_client(&server));
        let result = transport.extract("doc-1", &serde_json::json!({})).await.unwrap();
        assert_eq!(result.document.id(), "doc-1");
        assert_eq!(result.document.elements.len(), 1);
        assert_eq!(result.id.as_str(), "doc-1");
    }

    #[tokio::test]
    async fn task_transport_normalizes_to_document() {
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
                "data": { "content_list": [[{ "type": "title", "bbox": [0, 0, 10, 10], "content": { "level": 1, "title_content": [] } }]] }
            }));
        });
        let transport = MineruTransport::Task(test_client(&server));
        let result = transport.extract("doc-2", &serde_json::json!({})).await.unwrap();
        assert_eq!(result.document.elements.len(), 1);
        assert_eq!(result.document.elements[0].parts().1.kind(), "title");
    }
}
