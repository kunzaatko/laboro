//! Writes through the local Zotero API (Zotero 10's local write API, `design.md` D12 of
//! `metadata-translation`).
//!
//! Local writes need two headers the local reads do not: `Zotero-Server-ID`, the ID the local
//! server reports on every response (missing: 428, another instance's: 412), and `Zotero-API-Key`
//! with a *local* key, unrelated to zotero.org keys. A key comes from `POST /api/local/authorize`,
//! which shows a modal in Zotero and blocks until the user answers: "Always Allow" gives a
//! persistent key, "Allow" a key the first successful write consumes, "Deny" a 403. Persistent keys
//! are kept per server ID in a private file (mode 0600) below the cache directory; they are never
//! logged or printed. A 401 (key revoked or consumed) asks again, once per request. Every request,
//! the authorization included, goes through the generated SDK and the execution gateway.
//!
//! [`LocalWriteError::allows_web_fallback`] tells the reasons to write through the web API instead
//! (no local API, or one without write support) from those that end the operation (the user denied
//! access, the prompt failed). Only the metadata-translation operations write here; every other
//! write stays on the web API.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::zotero::client::{Client, ClientPolicies, REQUEST_TIMEOUT, Source};
use crate::zotero::contracts::WriteError;
use crate::zotero::driver::{LocalClient, ReadCapable, TransportClient, WriteCapable};
use crate::zotero::service::ZoteroService;
use crate::zotero::transport::{SERVER_ID_HEADER, ZoteroApiError};

/// The application name Zotero shows in its authorization prompt.
pub(crate) const APP_NAME: &str = "Laboro";
/// The key file below the cache directory.
pub(crate) const KEY_FILE: &str = "zotero-local-keys.json";
/// How long Laboro waits for the user to answer the authorization prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);

/// Local transport with the server ID and a local API key: reads and writes.
#[derive(Clone)]
pub struct LocalWriteClient {
    inner: Client,
}

impl TransportClient for LocalWriteClient {
    fn inner(&self) -> &Client {
        &self.inner
    }
}
impl ReadCapable for LocalWriteClient {}
impl WriteCapable for LocalWriteClient {}

/// Why the local API does not take the writes.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum LocalWriteError {
    #[error("local writes are not enabled")]
    NotEnabled,
    #[error("the local Zotero API is not available")]
    NoLocalApi,
    #[error("the local Zotero API did not answer: {0}")]
    Unreachable(String),
    #[error("this Zotero has no local write API (Zotero 10 or later has one)")]
    NoWriteApi,
    #[error(
        "write access for Laboro was denied in Zotero; nothing was written (run again and choose \
         \"Allow\" or \"Always Allow\" in Zotero's prompt)"
    )]
    Denied,
    #[error("asking Zotero for local write access failed: {0}")]
    Failed(String),
}

impl LocalWriteError {
    /// Whether the operation may write through the web API instead: only when the local API is not
    /// there or cannot write at all. A denial or a failed prompt ends the operation.
    pub(crate) fn allows_web_fallback(&self) -> bool {
        matches!(self, Self::NotEnabled | Self::NoLocalApi | Self::Unreachable(_) | Self::NoWriteApi)
    }
}

/// Persistent local API keys, one per Zotero server ID, in `<cache_dir>/zotero-local-keys.json`.
#[derive(Debug, Clone)]
pub(crate) struct LocalKeyStore {
    dir: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct KeyFile {
    keys: BTreeMap<String, String>,
}

impl LocalKeyStore {
    pub(crate) fn new(cache_dir: &Path) -> Self {
        Self {
            dir: cache_dir.to_path_buf(),
        }
    }

    fn read(&self) -> KeyFile {
        std::fs::read(self.dir.join(KEY_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write(&self, file: &KeyFile) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(file).map_err(std::io::Error::other)?;
        // The temporary file the atomic writer renames into place is created with mode 0600.
        crate::atomic_file::write(&self.dir, KEY_FILE, &bytes)
    }

    fn get(&self, server_id: &str) -> Option<String> {
        self.read().keys.remove(server_id)
    }

    fn put(&self, server_id: &str, key: &str) -> std::io::Result<()> {
        let mut file = self.read();
        file.keys.insert(server_id.to_owned(), key.to_owned());
        self.write(&file)
    }

    fn remove(&self, server_id: &str) -> std::io::Result<()> {
        let mut file = self.read();
        if file.keys.remove(server_id).is_some() {
            self.write(&file)?;
        }
        Ok(())
    }
}

/// The write service on the local API, holding the current local key.
pub(crate) struct LocalWriter {
    service: Mutex<ZoteroService<LocalWriteClient>>,
    /// The same transport with the prompt's long timeout, for the authorization request.
    prompt: ZoteroService<LocalWriteClient>,
    server_id: String,
    keys: LocalKeyStore,
}

impl LocalWriter {
    /// Opens local write access over the validated local read service: reads the server ID, then
    /// takes the stored key for it or asks Zotero for one (which waits for the user).
    pub(crate) async fn open(
        local: &ZoteroService<LocalClient>,
        keys: &LocalKeyStore,
    ) -> Result<Self, LocalWriteError> {
        let server_id = match local.local_server_id().await {
            Ok(Some(server_id)) => server_id,
            Ok(None) => return Err(LocalWriteError::NoWriteApi),
            Err(error) => return Err(LocalWriteError::Unreachable(error.to_string())),
        };
        let value = reqwest::header::HeaderValue::from_str(&server_id)
            .map_err(|_| LocalWriteError::Failed("the local server ID is not a valid header value".into()))?;
        let service = |timeout: Duration| {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(SERVER_ID_HEADER, value.clone());
            let base = local.gateway().sdk().baseurl.clone();
            let client = Client::with_headers(Source::Local, &base, &ClientPolicies::default().local, headers, timeout);
            ZoteroService {
                client: LocalWriteClient {
                    inner: client,
                },
                library_type: local.library_type,
                library_id: local.library_id,
                api_key: None,
            }
        };
        let writer = Self {
            service: Mutex::new(service(REQUEST_TIMEOUT)),
            prompt: service(PROMPT_TIMEOUT),
            server_id,
            keys: keys.clone(),
        };
        let key = match writer.keys.get(&writer.server_id) {
            Some(key) => key,
            None => writer.authorize().await?,
        };
        writer.service.lock().await.api_key = Some(key);
        Ok(writer)
    }

    /// The library type and ID the writer addresses.
    pub(crate) fn library(&self) -> (crate::zotero::indexing_source::LibraryType, i64) {
        (self.prompt.library_type, self.prompt.library_id)
    }

    /// Asks Zotero for a key (`POST /api/local/authorize`); stores it when it is persistent.
    async fn authorize(&self) -> Result<String, LocalWriteError> {
        tracing::info!("asking Zotero for local write access; answer the prompt in Zotero");
        match self.prompt.authorize_local_writes(APP_NAME, &self.server_id).await {
            Ok(grant) => {
                if grant.remember
                    && let Err(error) = self.keys.put(&self.server_id, &grant.key)
                {
                    tracing::warn!(%error, "the local Zotero API key could not be stored");
                }
                Ok(grant.key)
            }
            Err(ZoteroApiError::Api {
                status: 403,
                ..
            }) => Err(LocalWriteError::Denied),
            Err(ZoteroApiError::Api {
                status: 404 | 405 | 501,
                ..
            }) => Err(LocalWriteError::NoWriteApi),
            Err(ZoteroApiError::Api {
                status: 429,
                ..
            }) => Err(LocalWriteError::Failed(
                "Zotero refused more authorization requests for now (HTTP 429); try again in a minute".into(),
            )),
            Err(ZoteroApiError::Http(error)) if error.is_timeout() => Err(LocalWriteError::Failed(format!(
                "nobody answered Zotero's prompt within {} seconds",
                PROMPT_TIMEOUT.as_secs()
            ))),
            Err(ZoteroApiError::Http(error)) => Err(LocalWriteError::Failed(error.without_url().to_string())),
            Err(error) => Err(LocalWriteError::Failed(error.to_string())),
        }
    }

    /// Runs one write request; on a 401 the key was revoked or consumed, so it asks Zotero for a
    /// new key and runs the request once more. A denial then fails the request; the writes never
    /// move to the web API once the local API was chosen.
    pub(crate) async fn run<T, F, Fut>(&self, request: F) -> Result<T, WriteError>
    where
        F: Fn(ZoteroService<LocalWriteClient>) -> Fut,
        Fut: Future<Output = Result<T, WriteError>>,
    {
        let service = self.service.lock().await.clone();
        match request(service).await {
            Err(WriteError::Api {
                status: 401,
                ..
            }) => {
                if let Err(error) = self.keys.remove(&self.server_id) {
                    tracing::warn!(%error, "a revoked local Zotero API key could not be removed");
                }
                let key = self.authorize().await.map_err(|error| WriteError::Api {
                    status: 401,
                    message: error.to_string(),
                })?;
                let service = {
                    let mut current = self.service.lock().await;
                    current.api_key = Some(key);
                    current.clone()
                };
                request(service).await
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::client::no_throttle_no_backoff_policies;
    use crate::zotero::indexing_source::LibraryType;

    fn patch(fields: serde_json::Value) -> crate::zotero::generated::zotero_web::types::ItemPatch {
        serde_json::from_value(fields).expect("patch")
    }

    pub(crate) fn local_service(server: &httpmock::MockServer) -> ZoteroService<LocalClient> {
        let policies = no_throttle_no_backoff_policies();
        let client = Client::new(Source::Local, &format!("{}/api", server.base_url()), &policies.local);
        ZoteroService {
            client: LocalClient::from_shared_client_for_tests(client),
            library_type: LibraryType::Users,
            library_id: 0,
            api_key: None,
        }
    }

    #[test]
    fn keys_are_stored_per_server_in_a_private_file() {
        let dir = tempfile::tempdir().expect("dir");
        let store = LocalKeyStore::new(dir.path());
        assert_eq!(store.get("server-a"), None);
        store.put("server-a", "key-a").expect("put");
        store.put("server-b", "key-b").expect("put");
        assert_eq!(store.get("server-a").as_deref(), Some("key-a"));
        store.remove("server-a").expect("remove");
        assert_eq!(store.get("server-a"), None);
        assert_eq!(store.get("server-b").as_deref(), Some("key-b"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(KEY_FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[tokio::test]
    async fn without_a_server_id_there_is_no_local_write_api() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path("/api/users/0/items/top");
                then.status(200).header("Last-Modified-Version", "1").json_body(json!([]));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let opened = LocalWriter::open(&local_service(&server), &LocalKeyStore::new(dir.path())).await;
        assert!(matches!(opened, Err(LocalWriteError::NoWriteApi)));
    }

    #[tokio::test]
    async fn an_always_allow_grant_is_stored_and_sent_with_the_server_id() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path("/api/users/0/items/top");
                then.status(200)
                    .header("Zotero-Server-ID", "srv1")
                    .header("Last-Modified-Version", "1")
                    .json_body(json!([]));
            })
            .await;
        let authorize = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST)
                    .path("/api/local/authorize")
                    .header("zotero-server-id", "srv1")
                    .json_body(json!({"appName": "Laboro"}));
                then.status(200).json_body(json!({"key": "k".repeat(32), "remember": true}));
            })
            .await;
        let write = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/api/users/0/items/ABCD2345")
                    .header("zotero-server-id", "srv1")
                    .header("zotero-api-key", "k".repeat(32))
                    .json_body(json!({"DOI": "10.1/x"}));
                then.status(204).header("Last-Modified-Version", "8");
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        let writer = LocalWriter::open(&local_service(&server), &keys).await.expect("opened");
        let written = writer
            .run(|service| async move { service.patch_item("ABCD2345", 7, patch(json!({"DOI": "10.1/x"}))).await })
            .await
            .expect("written");
        assert_eq!(written.new_version, 8);
        authorize.assert_calls_async(1).await;
        write.assert_async().await;
        assert_eq!(keys.get("srv1"), Some("k".repeat(32)), "persistent keys are stored");

        // A second writer uses the stored key without asking again.
        LocalWriter::open(&local_service(&server), &keys).await.expect("opened");
        authorize.assert_calls_async(1).await;
    }

    #[tokio::test]
    async fn a_denied_prompt_is_an_error_and_an_old_zotero_falls_back() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path("/api/users/0/items/top");
                then.status(200)
                    .header("Zotero-Server-ID", "srv1")
                    .header("Last-Modified-Version", "1")
                    .json_body(json!([]));
            })
            .await;
        let deny = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(403).json_body(json!({"denied": true}));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        let opened = LocalWriter::open(&local_service(&server), &keys).await;
        assert!(
            matches!(&opened, Err(error @ LocalWriteError::Denied) if !error.allows_web_fallback()),
            "a denial ends the operation instead of falling back to the web API"
        );
        deny.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(404).body("No endpoint found");
            })
            .await;
        let opened = LocalWriter::open(&local_service(&server), &keys).await;
        assert!(matches!(&opened, Err(error @ LocalWriteError::NoWriteApi) if error.allows_web_fallback()));
    }

    #[tokio::test]
    async fn a_401_asks_for_a_new_key_and_retries_once() {
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path("/api/users/0/items/top");
                then.status(200)
                    .header("Zotero-Server-ID", "srv1")
                    .header("Last-Modified-Version", "1")
                    .json_body(json!([]));
            })
            .await;
        let authorize = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(200).json_body(json!({"key": "fresh", "remember": false}));
            })
            .await;
        let stale = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/api/users/0/items/ABCD2345")
                    .header("zotero-api-key", "stale");
                then.status(401).body("Invalid or expired API key");
            })
            .await;
        let fresh = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PATCH)
                    .path("/api/users/0/items/ABCD2345")
                    .header("zotero-api-key", "fresh");
                then.status(204).header("Last-Modified-Version", "3");
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        keys.put("srv1", "stale").expect("put");
        let writer = LocalWriter::open(&local_service(&server), &keys).await.expect("opened");
        let written = writer
            .run(|service| async move { service.patch_item("ABCD2345", 2, patch(json!({"title": "t"}))).await })
            .await
            .expect("written after re-authorization");
        assert_eq!(written.new_version, 3);
        stale.assert_calls_async(1).await;
        fresh.assert_calls_async(1).await;
        authorize.assert_calls_async(1).await;
        assert_eq!(keys.get("srv1"), None, "the revoked key is gone and a single-use key is not stored");
    }
}
