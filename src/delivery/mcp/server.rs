//! MCP server construction and transport startup.
//!
//! This module owns bringing the MCP server up: loading the centralized typed
//! configuration (the only allowed configuration source), constructing the
//! [`LaboroServer`] (from [`super::tools`]) once, and running it over the
//! transport `[mcp].transport` (or `laboro mcp --transport`) selects: rmcp's
//! stdio transport until it closes, or its Streamable HTTP server on a loopback
//! address until Ctrl-C. Transport selection belongs here, not in the tool router.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use anyhow::Context as _;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

use crate::config::{McpConfig, McpTransport, ResolvedConfig};
use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::profiles::VectorKind;
use crate::semantic::qdrant::QdrantStore;
use crate::semantic::rerank::RerankClient;
use crate::semantic::search::Searcher;
use crate::zotero::driver::WriteBackend;
use crate::zotero::local_write::LocalKeyStore;
use crate::zotero::translation::cache::TranslationCache;
use crate::zotero::translation::client::TranslatorClient;
use secrecy::ExposeSecret;

use super::reading::DocumentStore;
use super::tools::LaboroServer;

/// Start the MCP server over the transport of `mcp` and block until it ends.
///
/// Composes the Zotero capability value from the resolved application
/// configuration and resolves the secret reference for the web API key
/// command-scoped (MCP always needs it when a key is configured). Returns an
/// error if the driver cannot be constructed or the HTTP address cannot be
/// bound. `write_backend` (`laboro mcp --write-backend`) overrides
/// `[zotero].write_backend` for the whole server. A non-empty `scope` (`laboro mcp --scope`) limits
/// the server to those collections; an unknown or ambiguous one fails the start. Over HTTP every
/// session shares the one server built here.
pub(crate) async fn serve(
    resolved: ResolvedConfig,
    write_backend: Option<WriteBackend>,
    mcp: McpConfig,
    scope: &[String],
) -> anyhow::Result<()> {
    let api_key = resolved
        .zotero_api_key()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .map(|secret| secret.expose_secret().to_owned());
    let config = resolved.zotero_capability_value(api_key);
    let mut service = LaboroServer::connect(&config)
        .await?
        .with_semantic(semantic_search(&resolved))
        .with_usage_log(resolved.usage_log())
        .with_translator(
            TranslatorClient::new(&resolved.translator())
                .map(|client| client.with_cache(TranslationCache::new(&resolved.storage().cache_dir)))
                .map_err(|error| error.to_string()),
        )
        .with_local_writes(
            LocalKeyStore::new(&resolved.storage().cache_dir),
            write_backend.unwrap_or(resolved.zotero_write_backend()),
        )
        .with_documents(DocumentStore::new(&resolved.storage().cache_dir, &resolved.mineru()))
        .with_library_map(&resolved.storage().cache_dir)
        .with_max_response_chars(mcp.max_response_chars);
    if mcp.log_calls {
        let cache_dir = &resolved.storage().cache_dir;
        let log = super::call_log::CallLog::open(cache_dir)
            .with_context(|| format!("cannot open the call log in {}", cache_dir.display()))?;
        service = service.with_call_log(log);
    }
    if !scope.is_empty() {
        service = service.scoped(scope).await?;
    }
    match mcp.transport {
        McpTransport::Stdio => {
            let transport = rmcp::transport::stdio();
            let peer = rmcp::ServiceExt::serve(service, transport).await?;
            peer.waiting().await?;
        }
        McpTransport::Http => {
            let listener = tokio::net::TcpListener::bind(mcp.bind)
                .await
                .with_context(|| format!("cannot listen on {}", mcp.bind))?;
            let address = listener.local_addr().context("the listening address is unknown")?;
            // The default log filter shows errors only, so the URL is printed, not logged.
            if !crate::delivery::output::quiet() {
                eprintln!("laboro mcp: listening on http://{address}{}", mcp.path);
            }
            let shutdown = CancellationToken::new();
            tokio::spawn({
                let shutdown = shutdown.clone();
                async move {
                    if tokio::signal::ctrl_c().await.is_ok() {
                        shutdown.cancel();
                    }
                }
            });
            serve_http(service, listener, &mcp.path, shutdown).await.context("the MCP HTTP server failed")?;
        }
    }
    Ok(())
}

/// Serves `service` over MCP Streamable HTTP at `path` on `listener` until `shutdown` is cancelled,
/// then closes every session and returns once open connections have ended.
///
/// Every session gets a clone of `service`, whose parts are shared handles. Requests whose `Host`
/// or `Origin` is not local are answered with 403 by rmcp (DNS rebinding); requests without
/// `Origin` pass.
pub(crate) async fn serve_http(
    service: LaboroServer,
    listener: tokio::net::TcpListener,
    path: &str,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    let hosts = local_hosts(listener.local_addr()?.ip());
    let origins = hosts.iter().flat_map(|host| {
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.clone()
        };
        ["http", "https"].map(|scheme| format!("{scheme}://{host}:*"))
    });
    let config = StreamableHttpServerConfig::default()
        .with_allowed_origins(origins.collect::<Vec<_>>())
        .with_allowed_hosts(hosts)
        .with_cancellation_token(shutdown.child_token());
    let http =
        StreamableHttpService::new(move || Ok(service.clone()), Arc::new(LocalSessionManager::default()), config);
    let router = axum::Router::new().route_service(path, http);
    axum::serve(listener, router).with_graceful_shutdown(shutdown.cancelled_owned()).await
}

/// The host names a local client may use: the loopback names and the bound address.
fn local_hosts(bound: IpAddr) -> Vec<String> {
    let mut hosts: Vec<String> = ["localhost", "127.0.0.1", "::1"].map(str::to_owned).to_vec();
    let bound = bound.to_string();
    if !hosts.contains(&bound) {
        hosts.push(bound);
    }
    hosts
}

/// Builds the semantic search backend from the retrieval profiles, their indexes, embedding
/// endpoints and rerankers. Nothing here touches the network, so an unreachable Qdrant or endpoint
/// only fails searches, never startup.
pub(crate) fn semantic_search(resolved: &ResolvedConfig) -> Result<Searcher, String> {
    let retrieval = resolved.retrieval().map_err(|error| error.to_string())?;
    let profiles = resolved.profiles();
    let unavailable = |error: &dyn std::fmt::Display| format!("semantic search is unavailable: {error}");
    // What each profile needs: its embedding endpoints and its reranker.
    let mut needs = BTreeMap::new();
    for profile in retrieval.profiles.values() {
        let vectors = profile
            .prefetch
            .iter()
            .map(|prefetch| &prefetch.vector)
            .chain(profile.documents.as_ref().map(|stage| &stage.vector));
        let mut needed = Vec::new();
        for vector in vectors {
            if let Some(VectorKind::Dense {
                embedding,
            }) = profiles.vectors.get(vector).map(|vector| &vector.kind)
            {
                needed.push(Need::Embedding(embedding.clone()));
            }
        }
        needed.extend(profile.rerank.as_ref().map(|stage| Need::Reranker(stage.reranker.clone())));
        needs.insert(profile.name.clone(), needed);
    }
    // A client that cannot be built (its API key variable is not set) leaves out only the profiles
    // that need it.
    let mut embedders = BTreeMap::new();
    let mut clients = BTreeMap::new();
    let mut missing = BTreeMap::new();
    for need in needs.values().flatten().collect::<std::collections::BTreeSet<_>>() {
        let built = match need {
            Need::Embedding(name) => profiles
                .embeddings
                .get(name)
                .ok_or_else(|| format!("no endpoint {name}"))
                .and_then(|config| {
                    let key = resolved.embedding_api_key(name).map_err(|error| error.to_string())?;
                    EmbeddingClient::new(config, key).map_err(|error| error.to_string())
                })
                .map(|client| {
                    embedders.insert(name.clone(), client);
                }),
            Need::Reranker(name) => profiles
                .rerankers
                .get(name)
                .ok_or_else(|| format!("no reranker {name}"))
                .and_then(|config| {
                    let key = resolved.reranker_api_key(name).map_err(|error| error.to_string())?;
                    RerankClient::new(config, key).map_err(|error| error.to_string())
                })
                .map(|client| {
                    clients.insert(name.clone(), client);
                }),
        };
        if let Err(reason) = built {
            missing.insert(need.clone(), reason);
        }
    }
    let blocked = needs
        .into_iter()
        .filter_map(|(profile, needed)| {
            needed.iter().find_map(|need| missing.get(need).cloned()).map(|reason| (profile, reason))
        })
        .collect();
    let default = profiles.default_profile().and_then(|profile| profiles.indexes.get(&profile.index));
    let collection = default.map(|index| index.collection.as_str()).unwrap_or_default();
    let store = resolved
        .qdrant_api_key()
        .map_err(|error| unavailable(&error))
        .and_then(|key| QdrantStore::new(&resolved.qdrant(), collection, key).map_err(|error| unavailable(&error)))?;
    Ok(Searcher::new(profiles.clone(), store, embedders, clients).with_unavailable(blocked))
}

/// A client a retrieval profile needs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Need {
    Embedding(String),
    Reranker(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::client::ClientPolicies;
    use crate::zotero::config::ZoteroConfig;
    use crate::zotero::driver::TransportEnablement;
    use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

    /// A server without Zotero transports: listing tools needs none.
    async fn offline_server() -> LaboroServer {
        let config = ZoteroConfig {
            local_base_url: "http://127.0.0.1:9/api/".parse().expect("URL"),
            web_base_url: "http://127.0.0.1:9/".parse().expect("URL"),
            api_key: None,
            library: LibraryIdentity::new(LibraryType::Users, 0),
        };
        let enablement = TransportEnablement {
            local: false,
            remote: false,
        };
        LaboroServer::connect_with_policies(&config, enablement, &ClientPolicies::default()).await.expect("server")
    }

    /// Starts the HTTP server on an ephemeral loopback port; returns its endpoint URL.
    async fn start(shutdown: &CancellationToken) -> (String, tokio::task::JoinHandle<std::io::Result<()>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/mcp", listener.local_addr().expect("address"));
        let server = tokio::spawn(serve_http(offline_server().await, listener, "/mcp", shutdown.clone()));
        (url, server)
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().expect("client")
    }

    /// POSTs one JSON-RPC message the way a Streamable HTTP client does.
    fn post(
        client: &reqwest::Client,
        url: &str,
        session: Option<&str>,
        body: serde_json::Value,
    ) -> reqwest::RequestBuilder {
        let request = client
            .post(url)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .json(&body);
        match session {
            Some(session) => request.header("mcp-session-id", session).header("mcp-protocol-version", "2025-06-18"),
            None => request,
        }
    }

    fn initialize() -> serde_json::Value {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"}
            }
        })
    }

    /// The JSON-RPC response with `id` in an SSE (or plain JSON) body.
    fn response(body: &str, id: u64) -> serde_json::Value {
        body.lines()
            .map(|line| line.strip_prefix("data:").unwrap_or(line).trim())
            .filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok())
            .find(|message| message["id"] == id)
            .unwrap_or_else(|| panic!("no response {id} in {body:?}"))
    }

    #[tokio::test]
    async fn http_sessions_initialize_and_list_tools_then_shut_down() {
        let shutdown = CancellationToken::new();
        let (url, server) = start(&shutdown).await;
        let client = client();

        let answer = post(&client, &url, None, initialize()).send().await.expect("initialize");
        assert!(answer.status().is_success(), "{}", answer.status());
        let session = answer.headers()["mcp-session-id"].to_str().expect("session id").to_owned();
        let initialized = response(&answer.text().await.expect("body"), 1);
        assert!(initialized["result"]["instructions"].as_str().is_some_and(|text| !text.is_empty()));

        let notified = post(
            &client,
            &url,
            Some(&session),
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .send()
        .await
        .expect("initialized");
        assert!(notified.status().is_success(), "{}", notified.status());

        let listed =
            post(&client, &url, Some(&session), serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
                .send()
                .await
                .expect("tools/list");
        let tools = response(&listed.text().await.expect("body"), 2);
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert!(names.contains(&"zotero_search_items"), "{names:?}");

        // A tool that fails answers with an error result the model sees; an unknown tool is a
        // protocol error.
        let call = |id: u64, name: &str| {
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": name, "arguments": {"query": "attention"}}})
        };
        let failed =
            post(&client, &url, Some(&session), call(3, "zotero_semantic_search")).send().await.expect("tools/call");
        let failed = response(&failed.text().await.expect("body"), 3);
        assert_eq!(failed["result"]["isError"], true, "{failed}");
        assert!(failed["result"]["content"][0]["text"].as_str().is_some_and(|text| text.contains("semantic search")));
        let unknown = post(&client, &url, Some(&session), call(4, "no_such_tool")).send().await.expect("unknown tool");
        let unknown = response(&unknown.text().await.expect("body"), 4);
        assert!(unknown.get("error").is_some() && unknown.get("result").is_none(), "{unknown}");

        // Only the endpoint path is served.
        let elsewhere = post(&client, &url.replace("/mcp", "/other"), None, initialize()).send().await.expect("other");
        assert_eq!(elsewhere.status(), reqwest::StatusCode::NOT_FOUND);

        shutdown.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(10), server)
            .await
            .expect("shut down in time")
            .expect("task")
            .expect("server");
    }

    #[tokio::test]
    async fn http_refuses_foreign_origins_and_serves_local_ones() {
        let shutdown = CancellationToken::new();
        let (url, server) = start(&shutdown).await;
        let client = client();
        let foreign = post(&client, &url, None, initialize())
            .header("origin", "https://evil.example")
            .send()
            .await
            .expect("foreign");
        assert_eq!(foreign.status(), reqwest::StatusCode::FORBIDDEN);
        for origin in ["http://localhost:5173", "http://127.0.0.1:8080"] {
            let local = post(&client, &url, None, initialize()).header("origin", origin).send().await.expect("local");
            assert!(local.status().is_success(), "{origin}: {}", local.status());
        }
        shutdown.cancel();
        let _ = server.await;
    }
}
