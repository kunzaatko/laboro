//! MCP server construction and stdio transport startup.
//!
//! This module owns bringing the MCP server up: loading the centralized typed
//! configuration (the only allowed configuration source), constructing the
//! [`LaboroServer`] (from [`super::tools`]), and running the rmcp stdio
//! transport until it closes. It is the intended extension point for the
//! future HTTP MCP transport — transport selection belongs here, not in the
//! tool router.

use crate::config::ResolvedConfig;
use crate::semantic::embedding::EmbeddingClient;
use crate::semantic::qdrant::QdrantStore;
use crate::semantic::search::Searcher;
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
/// error if the driver cannot be constructed.
pub(crate) async fn serve(resolved: ResolvedConfig) -> anyhow::Result<()> {
    let api_key = resolved
        .zotero_api_key()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .map(|secret| secret.expose_secret().to_owned());
    let config = resolved.zotero_capability_value(api_key);
    let service = LaboroServer::connect(&config)
        .await?
        .with_semantic(semantic_search(&resolved))
        .with_translator(
            TranslatorClient::new(&resolved.translator())
                .map(|client| client.with_cache(TranslationCache::new(&resolved.storage().cache_dir)))
                .map_err(|error| error.to_string()),
        )
        .with_local_writes(LocalKeyStore::new(&resolved.storage().cache_dir))
        .with_documents(DocumentStore::new(&resolved.storage().cache_dir, &resolved.mineru(), resolved.chunking()));
    let transport = rmcp::transport::stdio();
    let peer = rmcp::ServiceExt::serve(service, transport).await?;
    peer.waiting().await?;
    Ok(())
}

/// Builds the semantic search backend from `[embedding]` and `[qdrant]`. Nothing here touches the
/// network, so an unreachable Qdrant or endpoint only fails searches, never startup.
pub(crate) fn semantic_search(resolved: &ResolvedConfig) -> Result<Searcher, String> {
    let embedding = resolved.embedding().map_err(|error| format!("semantic search is not configured: {error}"))?;
    let qdrant = resolved.qdrant();
    let unavailable = |error: &dyn std::fmt::Display| format!("semantic search is unavailable: {error}");
    let embedder = resolved
        .embedding_api_key()
        .map_err(|error| unavailable(&error))
        .and_then(|key| EmbeddingClient::new(&embedding, key).map_err(|error| unavailable(&error)))?;
    let store = resolved
        .qdrant_api_key()
        .map_err(|error| unavailable(&error))
        .and_then(|key| QdrantStore::new(&qdrant, key).map_err(|error| unavailable(&error)))?;
    Ok(Searcher::new(embedder, store, embedding.query_prefix, qdrant.collection, resolved.search()))
}
