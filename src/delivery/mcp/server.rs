//! MCP server construction and stdio transport startup.
//!
//! This module owns bringing the MCP server up: loading the centralized typed
//! configuration (the only allowed configuration source), constructing the
//! [`LaboroServer`] (from [`super::tools`]), and running the rmcp stdio
//! transport until it closes. It is the intended extension point for the
//! future HTTP MCP transport — transport selection belongs here, not in the
//! tool router.

use std::collections::BTreeMap;

use crate::config::ResolvedConfig;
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

use super::resources::DocumentStore;
use super::tools::LaboroServer;

/// Start the MCP server on stdio and block until the transport closes.
///
/// Composes the Zotero capability value from the resolved application
/// configuration and resolves the secret reference for the web API key
/// command-scoped (MCP always needs it when a key is configured). Returns an
/// error if the driver cannot be constructed. `write_backend` (`laboro mcp
/// --write-backend`) overrides `[zotero].write_backend` for the whole session.
pub(crate) async fn serve(resolved: ResolvedConfig, write_backend: Option<WriteBackend>) -> anyhow::Result<()> {
    let api_key = resolved
        .zotero_api_key()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .map(|secret| secret.expose_secret().to_owned());
    let config = resolved.zotero_capability_value(api_key);
    let service = LaboroServer::connect(&config)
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
        .with_documents(DocumentStore::new(&resolved.storage().cache_dir, &resolved.mineru(), resolved.chunking()));
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}

/// Builds the semantic search backend from the retrieval profiles, their indexes, embedding
/// endpoints and rerankers. Nothing here touches the network, so an unreachable Qdrant or endpoint
/// only fails searches, never startup.
pub(crate) fn semantic_search(resolved: &ResolvedConfig) -> Result<Searcher, String> {
    let retrieval = resolved.retrieval().map_err(|error| error.to_string())?;
    let profiles = resolved.profiles();
    let unavailable = |error: &dyn std::fmt::Display| format!("semantic search is unavailable: {error}");
    let mut endpoints = std::collections::BTreeSet::new();
    let mut rerankers = std::collections::BTreeSet::new();
    for profile in retrieval.profiles.values() {
        let vectors = profile
            .prefetch
            .iter()
            .map(|prefetch| &prefetch.vector)
            .chain(profile.documents.as_ref().map(|stage| &stage.vector));
        for vector in vectors {
            if let Some(VectorKind::Dense {
                embedding,
            }) = profiles.vectors.get(vector).map(|vector| &vector.kind)
            {
                endpoints.insert(embedding.clone());
            }
        }
        rerankers.extend(profile.rerank.as_ref().map(|stage| stage.reranker.clone()));
    }
    let mut embedders = BTreeMap::new();
    for name in endpoints {
        let config = profiles.embeddings.get(&name).ok_or_else(|| unavailable(&format!("no endpoint {name}")))?;
        let key = resolved.embedding_api_key(&name).map_err(|error| unavailable(&error))?;
        embedders.insert(name, EmbeddingClient::new(config, key).map_err(|error| unavailable(&error))?);
    }
    let mut clients = BTreeMap::new();
    for name in rerankers {
        let config = profiles.rerankers.get(&name).ok_or_else(|| unavailable(&format!("no reranker {name}")))?;
        let key = resolved.reranker_api_key(&name).map_err(|error| unavailable(&error))?;
        clients.insert(name, RerankClient::new(config, key).map_err(|error| unavailable(&error))?);
    }
    let default = profiles.default_profile().and_then(|profile| profiles.indexes.get(&profile.index));
    let collection = default.map(|index| index.collection.as_str()).unwrap_or_default();
    let store = resolved
        .qdrant_api_key()
        .map_err(|error| unavailable(&error))
        .and_then(|key| QdrantStore::new(&resolved.qdrant(), collection, key).map_err(|error| unavailable(&error)))?;
    Ok(Searcher::new(profiles.clone(), store, embedders, clients))
}
