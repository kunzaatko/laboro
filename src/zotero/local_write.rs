//! Writes through the local Zotero API (Zotero 10's local write API; `design.md` D4 and D5 of
//! `local-first-writes`).
//!
//! Local writes need two headers the local reads do not: `Zotero-Server-ID`, the ID the local
//! server reports on every response (missing: 428, another instance's: 412), and `Zotero-API-Key`
//! with a *local* key, unrelated to zotero.org keys. A key comes from `POST /api/local/authorize`,
//! which shows a modal in Zotero and blocks until the user answers: "Always Allow" gives a
//! persistent key, "Allow" a key the first successful write consumes, "Deny" a 403. Persistent keys
//! are kept per server ID in a private file (mode 0600) below the cache directory; they are never
//! logged or printed. Every request, the authorization included, goes through the generated SDK and
//! the execution gateway.
//!
//! A write session ([`open`]) is a [`ZoteroService`] over a [`LocalWriteClient`]: the same request
//! shapes as the web API (items, collections, attachments and the file upload, whose URL points at
//! the local server). Its [`LocalAuth`] holds the session's key; a 401 (key revoked or consumed)
//! asks Zotero for a new key once and resends that request, and a refusal is remembered for the rest
//! of the session, so a denied prompt is never shown twice.
//!
//! [`LocalWriteError::allows_web_fallback`] tells the reasons to write through the web API instead
//! (no local API, one without write support, another Zotero instance) from those that end the
//! operation (the user denied access, the prompt failed).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::zotero::client::{Client, ClientPolicies, REQUEST_TIMEOUT, Source};
use crate::zotero::driver::{LocalClient, ReadCapable, TransportClient, WriteCapable};
use crate::zotero::service::ZoteroService;
use crate::zotero::transport::{SERVER_ID_HEADER, ZoteroApiError};

/// The application name Zotero shows in its authorization prompt.
pub(crate) const APP_NAME: &str = "Laboro";
/// The key file below the cache directory.
pub(crate) const KEY_FILE: &str = "zotero-local-keys.json";
/// How long Laboro waits for the user to answer the authorization prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);

/// How the user selects the web API instead, named by every refusal of local writes.
pub(crate) const WEB_BACKEND_HINT: &str = "to write through the web API instead, pass `--write-backend web` (for \
                                           the MCP server: in the `laboro mcp` arguments of the MCP client \
                                           configuration) or set `write_backend = \"web\"` in `[zotero]`";

/// Local transport with the server ID and a local API key: reads and writes.
#[derive(Clone)]
pub struct LocalWriteClient {
    inner: Client,
    /// The key of the write session; `None` for a dry-run preview, which never sends a request.
    auth: Option<Arc<LocalAuth>>,
}

impl TransportClient for LocalWriteClient {
    fn inner(&self) -> &Client {
        &self.inner
    }

    fn local_auth(&self) -> Option<&LocalAuth> {
        self.auth.as_deref()
    }
}
impl ReadCapable for LocalWriteClient {}
impl WriteCapable for LocalWriteClient {}

/// The transport of the authorization request: the local API with the prompt's long timeout.
#[derive(Clone)]
struct PromptClient {
    inner: Client,
}

impl TransportClient for PromptClient {
    fn inner(&self) -> &Client {
        &self.inner
    }
}

/// Why the local API does not take the writes.
#[derive(Debug, Clone, thiserror::Error)]
pub enum LocalWriteError {
    #[error("local writes are not enabled")]
    NotEnabled,
    #[error("the local Zotero API is not available (Zotero is not running, or its local API is disabled)")]
    NoLocalApi,
    #[error("the local Zotero API did not answer: {0}")]
    Unreachable(String),
    #[error("this Zotero has no local write API (Zotero 10 or later has one)")]
    NoWriteApi,
    #[error("another Zotero instance answers the local API than when Laboro started (its Zotero-Server-ID changed)")]
    ServerChanged,
    #[error(
        "write access for Laboro was denied in Zotero; nothing was written. Run again and choose \"Allow\" or \
         \"Always Allow\" in Zotero's prompt (`laboro zotero authorize` asks ahead of time); {WEB_BACKEND_HINT}"
    )]
    Denied,
    #[error(
        "no local API key is stored for this Zotero and Laboro may not ask for one here; run `laboro zotero \
         authorize`"
    )]
    NoStoredKey,
    #[error("asking Zotero for local write access failed: {0}; {WEB_BACKEND_HINT}")]
    Failed(String),
}

impl LocalWriteError {
    /// Whether the operation may write through the web API instead: only when the local API is not
    /// there, cannot write at all, or is another Zotero instance. A denial or a failed prompt ends
    /// the operation.
    pub(crate) fn allows_web_fallback(&self) -> bool {
        matches!(
            self,
            Self::NotEnabled | Self::NoLocalApi | Self::Unreachable(_) | Self::NoWriteApi | Self::ServerChanged
        )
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

    /// Whether a key is stored for `server_id` (the key itself never leaves this module).
    pub(crate) fn contains(&self, server_id: &str) -> bool {
        self.read().keys.contains_key(server_id)
    }

    fn put(&self, server_id: &str, key: &str) -> std::io::Result<()> {
        let mut file = self.read();
        file.keys.insert(server_id.to_owned(), key.to_owned());
        self.write(&file)
    }

    /// Removes the key of `server_id` (only if it is still `key`, when given); whether one was removed.
    fn remove(&self, server_id: &str, key: Option<&str>) -> std::io::Result<bool> {
        let mut file = self.read();
        if key.is_some_and(|key| file.keys.get(server_id).is_some_and(|stored| stored != key)) {
            return Ok(false);
        }
        let removed = file.keys.remove(server_id).is_some();
        if removed {
            self.write(&file)?;
        }
        Ok(removed)
    }
}

/// A key Zotero granted.
struct Grant {
    key: String,
    /// "Always Allow": the key is persistent and was stored.
    remember: bool,
}

/// The key of one local write session and the way to ask Zotero for another.
pub struct LocalAuth {
    state: Mutex<AuthState>,
    /// The local API with the prompt's long timeout, for the authorization request.
    prompt: ZoteroService<PromptClient>,
    server_id: String,
    keys: LocalKeyStore,
    /// Whether a missing or rejected key may show Zotero's prompt (the live tests never do).
    may_prompt: bool,
}

#[derive(Default)]
struct AuthState {
    key: Option<String>,
    /// Why the session may not write any more (a denial); later requests fail with it at once.
    refused: Option<LocalWriteError>,
}

impl LocalAuth {
    /// The current key (empty when there is none, which the local API answers with 401 or 403).
    pub(crate) async fn key(&self) -> String {
        self.state.lock().await.key.clone().unwrap_or_default()
    }

    /// After a 401 to a request sent with `rejected`: forgets that key and asks Zotero for a new
    /// one. Concurrent requests rejected for the same key share one prompt; a refusal ends the
    /// session.
    pub(crate) async fn renew(&self, rejected: &str) -> Result<String, LocalWriteError> {
        let mut state = self.state.lock().await;
        if let Some(refused) = &state.refused {
            return Err(refused.clone());
        }
        if let Some(current) = state.key.as_ref().filter(|current| current.as_str() != rejected) {
            return Ok(current.clone());
        }
        state.key = None;
        if let Err(error) = self.keys.remove(&self.server_id, Some(rejected)) {
            tracing::warn!(%error, "a revoked local Zotero API key could not be removed");
        }
        match self.authorize().await {
            Ok(grant) => {
                state.key = Some(grant.key.clone());
                Ok(grant.key)
            }
            Err(error) => {
                state.refused = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Asks Zotero for a key (`POST /api/local/authorize`); stores it when it is persistent.
    async fn authorize(&self) -> Result<Grant, LocalWriteError> {
        if !self.may_prompt {
            return Err(LocalWriteError::NoStoredKey);
        }
        tracing::info!("asking Zotero for local write access; answer the prompt in Zotero");
        match self.prompt.authorize_local_writes(APP_NAME, &self.server_id).await {
            Ok(grant) => {
                if grant.remember
                    && let Err(error) = self.keys.put(&self.server_id, &grant.key)
                {
                    tracing::warn!(%error, "the local Zotero API key could not be stored");
                }
                Ok(Grant {
                    key: grant.key,
                    remember: grant.remember,
                })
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
}

/// The `Zotero-Server-ID` of the running Zotero; [`LocalWriteError::NoWriteApi`] when it sends none.
async fn server_id_of(local: &ZoteroService<LocalClient>) -> Result<String, LocalWriteError> {
    match local.local_server_id().await {
        Ok(Some(server_id)) => Ok(server_id),
        Ok(None) => Err(LocalWriteError::NoWriteApi),
        Err(error) => Err(LocalWriteError::Unreachable(error.to_string())),
    }
}

/// A local-API client sending `server_id` with every request.
fn local_client(
    local: &ZoteroService<LocalClient>,
    server_id: &str,
    timeout: Duration,
) -> Result<Client, LocalWriteError> {
    let value = reqwest::header::HeaderValue::from_str(server_id)
        .map_err(|_| LocalWriteError::Failed("the local server ID is not a valid header value".into()))?;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(SERVER_ID_HEADER, value);
    let base = &local.gateway().sdk().baseurl;
    Ok(Client::with_headers(Source::Local, base, &ClientPolicies::default().local, headers, timeout))
}

/// A service over the local API's library with `client`.
fn service_with<C>(local: &ZoteroService<LocalClient>, client: C) -> ZoteroService<C> {
    ZoteroService {
        client,
        library_type: local.library_type,
        library_id: local.library_id,
        api_key: None,
    }
}

/// The authorization state for the running Zotero (its server ID read once).
fn auth_for(
    local: &ZoteroService<LocalClient>,
    server_id: String,
    keys: &LocalKeyStore,
    may_prompt: bool,
) -> Result<LocalAuth, LocalWriteError> {
    let prompt = PromptClient {
        inner: local_client(local, &server_id, PROMPT_TIMEOUT)?,
    };
    Ok(LocalAuth {
        state: Mutex::new(AuthState::default()),
        prompt: service_with(local, prompt),
        server_id,
        keys: keys.clone(),
        may_prompt,
    })
}

/// Opens a local write session over the validated local read service: reads the server ID (which
/// must be `expected_server_id` when one was seen at startup), then takes the stored key for it or
/// asks Zotero for one (which waits for the user).
pub(crate) async fn open(
    local: &ZoteroService<LocalClient>,
    keys: &LocalKeyStore,
    expected_server_id: Option<&str>,
    may_prompt: bool,
) -> Result<ZoteroService<LocalWriteClient>, LocalWriteError> {
    let server_id = server_id_of(local).await?;
    if expected_server_id.is_some_and(|expected| expected != server_id) {
        return Err(LocalWriteError::ServerChanged);
    }
    let inner = local_client(local, &server_id, REQUEST_TIMEOUT)?;
    let auth = auth_for(local, server_id, keys, may_prompt)?;
    let key = match keys.get(&auth.server_id) {
        Some(key) => key,
        None => auth.authorize().await?.key,
    };
    auth.state.lock().await.key = Some(key);
    Ok(service_with(
        local,
        LocalWriteClient {
            inner,
            auth: Some(Arc::new(auth)),
        },
    ))
}

/// A local write service for dry runs: it validates and plans operations but has no key and must
/// never send a request (a dry run asks Zotero nothing).
pub(crate) fn preview(local: &ZoteroService<LocalClient>) -> ZoteroService<LocalWriteClient> {
    service_with(
        local,
        LocalWriteClient {
            inner: local.gateway().clone(),
            auth: None,
        },
    )
}

/// What `laboro zotero authorize` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Authorization {
    /// "Always Allow": a persistent key is stored.
    Stored,
    /// A key for this Zotero was already stored; nothing was asked.
    AlreadyStored,
    /// "Allow": a single-use key, which is not stored (the next write asks again).
    SingleUse,
    /// `--forget`: the stored key was deleted.
    Forgotten,
    /// `--forget`: no key was stored for this Zotero.
    NothingToForget,
}

/// Requests and stores a key for the running Zotero without writing anything, or with `forget`
/// deletes the stored one.
pub(crate) async fn authorize_ahead(
    local: &ZoteroService<LocalClient>,
    keys: &LocalKeyStore,
    forget: bool,
) -> Result<Authorization, LocalWriteError> {
    let server_id = server_id_of(local).await?;
    if forget {
        return match keys.remove(&server_id, None) {
            Ok(true) => Ok(Authorization::Forgotten),
            Ok(false) => Ok(Authorization::NothingToForget),
            Err(error) => Err(LocalWriteError::Failed(format!("the key file could not be written: {error}"))),
        };
    }
    if keys.contains(&server_id) {
        return Ok(Authorization::AlreadyStored);
    }
    let grant = auth_for(local, server_id, keys, true)?.authorize().await?;
    Ok(if grant.remember {
        Authorization::Stored
    } else {
        Authorization::SingleUse
    })
}

/// Whether a key is stored for the running Zotero (`None`: no local write API answers).
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn key_stored(local: &ZoteroService<LocalClient>, keys: &LocalKeyStore) -> Option<bool> {
    server_id_of(local).await.ok().map(|server_id| keys.contains(&server_id))
}

/// The local transport and stored key of the running Zotero, for the live write tests' fixture
/// client (`None` when no key is stored). The key must never be printed.
#[cfg(feature = "test-support")]
pub(crate) async fn fixture_access(
    local: &ZoteroService<LocalClient>,
    keys: &LocalKeyStore,
) -> Option<(Client, String)> {
    let server_id = server_id_of(local).await.ok()?;
    let key = keys.get(&server_id)?;
    Some((local_client(local, &server_id, REQUEST_TIMEOUT).ok()?, key))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::client::no_throttle_no_backoff_policies;
    use crate::zotero::contracts::WriteError;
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

    async fn serve_server_id(server: &httpmock::MockServer, server_id: &str) {
        let server_id = server_id.to_owned();
        server
            .mock_async(move |when, then| {
                when.method(httpmock::Method::GET).path("/api/users/0/items/top");
                then.status(200)
                    .header("Zotero-Server-ID", server_id)
                    .header("Last-Modified-Version", "1")
                    .json_body(json!([]));
            })
            .await;
    }

    #[test]
    fn keys_are_stored_per_server_in_a_private_file() {
        let dir = tempfile::tempdir().expect("dir");
        let store = LocalKeyStore::new(dir.path());
        assert_eq!(store.get("server-a"), None);
        store.put("server-a", "key-a").expect("put");
        store.put("server-b", "key-b").expect("put");
        assert_eq!(store.get("server-a").as_deref(), Some("key-a"));
        assert!(store.contains("server-b"));
        assert!(!store.remove("server-a", Some("other")).expect("remove"), "only the rejected key is removed");
        assert!(store.remove("server-a", Some("key-a")).expect("remove"));
        assert_eq!(store.get("server-a"), None);
        assert!(!store.remove("server-a", None).expect("remove"));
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
        let opened = open(&local_service(&server), &LocalKeyStore::new(dir.path()), None, true).await;
        assert!(matches!(opened, Err(LocalWriteError::NoWriteApi)));
    }

    #[tokio::test]
    async fn another_zotero_instance_falls_back() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv2").await;
        let dir = tempfile::tempdir().expect("dir");
        let opened = open(&local_service(&server), &LocalKeyStore::new(dir.path()), Some("srv1"), true).await;
        assert!(matches!(&opened, Err(error @ LocalWriteError::ServerChanged) if error.allows_web_fallback()));
    }

    #[tokio::test]
    async fn an_always_allow_grant_is_stored_and_sent_with_the_server_id() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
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
        let service = open(&local_service(&server), &keys, Some("srv1"), true).await.expect("opened");
        let written = service.patch_item("ABCD2345", 7, patch(json!({"DOI": "10.1/x"}))).await.expect("written");
        assert_eq!(written.new_version, 8);
        authorize.assert_calls_async(1).await;
        write.assert_async().await;
        assert_eq!(keys.get("srv1"), Some("k".repeat(32)), "persistent keys are stored");

        // A second session uses the stored key without asking again.
        open(&local_service(&server), &keys, None, true).await.expect("opened");
        authorize.assert_calls_async(1).await;
    }

    #[tokio::test]
    async fn a_denied_prompt_is_an_error_naming_the_override_and_an_old_zotero_falls_back() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
        let deny = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(403).json_body(json!({"denied": true}));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        let opened = open(&local_service(&server), &keys, None, true).await;
        assert!(
            matches!(&opened, Err(error @ LocalWriteError::Denied) if !error.allows_web_fallback()),
            "a denial ends the operation instead of falling back to the web API"
        );
        let message = LocalWriteError::Denied.to_string();
        assert!(message.contains("--write-backend web") && message.contains("write_backend = \"web\""), "{message}");
        deny.delete_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(404).body("No endpoint found");
            })
            .await;
        let opened = open(&local_service(&server), &keys, None, true).await;
        assert!(matches!(&opened, Err(error @ LocalWriteError::NoWriteApi) if error.allows_web_fallback()));
    }

    #[tokio::test]
    async fn a_401_asks_for_a_new_key_and_retries_once() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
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
        let service = open(&local_service(&server), &keys, None, true).await.expect("opened");
        let written = service
            .patch_item("ABCD2345", 2, patch(json!({"title": "t"})))
            .await
            .expect("written after re-authorization");
        assert_eq!(written.new_version, 3);
        stale.assert_calls_async(1).await;
        fresh.assert_calls_async(1).await;
        authorize.assert_calls_async(1).await;
        assert_eq!(keys.get("srv1"), None, "the revoked key is gone and a single-use key is not stored");
    }

    #[tokio::test]
    async fn a_refused_renewal_ends_the_session_without_asking_again() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
        let deny = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(403);
            })
            .await;
        let rejected = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::PATCH).path("/api/users/0/items/ABCD2345");
                then.status(401);
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        keys.put("srv1", "revoked").expect("put");
        let service = open(&local_service(&server), &keys, None, true).await.expect("opened");
        for _ in 0..2 {
            let error = service.patch_item("ABCD2345", 2, patch(json!({"title": "t"}))).await.expect_err("denied");
            assert!(
                matches!(&error, WriteError::Api { status: 401, message } if message.contains("--write-backend web")),
                "{error}"
            );
        }
        deny.assert_calls_async(1).await;
        rejected.assert_calls_async(2).await;
    }

    #[tokio::test]
    async fn without_prompts_a_missing_or_rejected_key_never_asks_zotero() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
        let authorize = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(200).json_body(json!({"key": "k", "remember": true}));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        let opened = open(&local_service(&server), &keys, None, false).await;
        assert!(matches!(opened, Err(LocalWriteError::NoStoredKey)));
        assert_eq!(key_stored(&local_service(&server), &keys).await, Some(false));
        authorize.assert_calls_async(0).await;
    }

    #[tokio::test]
    async fn authorizing_ahead_stores_a_key_and_forget_deletes_it() {
        let server = httpmock::MockServer::start_async().await;
        serve_server_id(&server, "srv1").await;
        let authorize = server
            .mock_async(|when, then| {
                when.method(httpmock::Method::POST).path("/api/local/authorize");
                then.status(200).json_body(json!({"key": "k", "remember": true}));
            })
            .await;
        let dir = tempfile::tempdir().expect("dir");
        let keys = LocalKeyStore::new(dir.path());
        let local = local_service(&server);
        assert_eq!(authorize_ahead(&local, &keys, false).await.expect("authorized"), Authorization::Stored);
        assert_eq!(key_stored(&local, &keys).await, Some(true));
        assert_eq!(authorize_ahead(&local, &keys, false).await.expect("stored"), Authorization::AlreadyStored);
        authorize.assert_calls_async(1).await;
        assert_eq!(authorize_ahead(&local, &keys, true).await.expect("forgot"), Authorization::Forgotten);
        assert_eq!(authorize_ahead(&local, &keys, true).await.expect("forgot"), Authorization::NothingToForget);
        assert_eq!(key_stored(&local, &keys).await, Some(false));
    }
}
