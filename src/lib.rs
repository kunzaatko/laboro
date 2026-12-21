//! Library facade for the `laboro` crate.
//!
//! This crate provides the Zotero MCP server and RAG indexing pipeline. The
//! main binary entry point is in `src/main.rs`; this lib target exists so that
//! the `laboro-tests` workspace member can depend on the crate via a path
//! dependency and access a narrow test-support surface.
//!
//! ## Public API surface
//!
//! The public API is intentionally small (per `ARCHITECTURE.md`): it exposes the
//! [`test_support`] module (re-exporting the minimal types the tests workspace
//! member needs) and a narrow [`mcp_server`] compatibility facade (the server
//! type used by `examples/list_tools.rs`). The internal modules
//! ([`zotero`], [`delivery`]) are private to the lib crate; their types reach
//! external consumers only through those curated exports.

mod atomic_file;
mod config;
mod delivery;
mod format;
mod retry;
mod semantic;
mod text;
mod theme;
mod zotero;

/// Narrow public facade for the MCP server surface.
///
/// The delivery implementation lives at the private [`delivery::mcp`] module.
/// This facade re-exports only the curated entry points external consumers need
/// (currently the server type used by `examples/list_tools.rs`); the rest of
/// the delivery surface stays internal.
pub mod mcp_server {
    pub use crate::delivery::mcp::LaboroServer;
}

#[cfg(test)]
#[path = "httpmock_client_tests.rs"]
mod httpmock_client_tests;

#[cfg(test)]
mod routing_boundary_tests;

#[cfg(test)]
#[allow(dead_code, reason = "unit tests exercise selected pure build generators")]
#[path = "../build_support/mod.rs"]
mod build_support;
#[cfg(test)]
mod schema_codegen_tests;

/// Binary entry point: installs the log subscriber, parses the command line and runs the
/// selected command.
///
/// The binary target is a one-line wrapper over this function so the whole
/// module tree is compiled once, as part of the library.
#[doc(hidden)]
pub async fn run() -> std::process::ExitCode {
    delivery::cli::run().await
}

#[cfg(feature = "test-support")]
#[doc(hidden)]
/// Narrow re-exports for the `laboro-tests` workspace member.
///
/// This module exposes only the types the tests member needs for fixture
/// management and integration tests. Internal module structure is not
/// exposed — the tests member imports from `test_support` rather than from
/// the internal modules directly.
///
/// ## What's exposed
///
/// - [`ZoteroConfig`] — configuration loaded from environment variables
/// - [`ZoteroApiError`] — integration-layer error type
/// - [`zotero_web`] — progenitor-generated web client and types
/// - [`LibraryIdentity`] / [`LibraryType`] — typed active-library identity
/// - [`ZoteroDriver`] / [`SelectedReadService`] — shared driver + selected read facade
/// - [`ReadError`] — read service error type
/// - [`VersionedResponse`] — read response with version context
/// - [`ZoteroService`] / [`RemoteClient`] — shared write-capable service substrate
/// - [`WriteError`] — write service error type (includes `Conflict` variant)
/// - [`WriteResult`] — write response with updated version
pub mod test_support {
    use anyhow::Context as _;

    pub use crate::zotero::config::ZoteroConfig;
    pub use crate::zotero::transport::ZoteroApiError;

    /// Test-only environment configuration loader with the historical
    /// `ZoteroConfig::from_env` defaults.
    ///
    /// Production code MUST use the centralized typed configuration loader
    /// (`config::load`); this helper exists so the integration-test harness
    /// keeps its fixture behavior when the real environment provides the
    /// allowlisted `ZOTERO_*` variables. Only configuration-value setup; no
    /// networking.
    pub fn zotero_config_from_default_env() -> anyhow::Result<ZoteroConfig> {
        let base_url = |variable: &str, default: &str| {
            reqwest::Url::parse(&std::env::var(variable).unwrap_or_else(|_| default.into()))
                .with_context(|| format!("{variable} is not an absolute URL"))
        };
        let local_base_url = base_url("ZOTERO_LOCAL_BASE_URL", "http://localhost:23119/api/")?;
        let web_base_url = base_url("ZOTERO_WEB_BASE_URL", "https://api.zotero.org")?;
        let api_key = std::env::var("ZOTERO_API_KEY").ok().filter(|s| !s.is_empty());
        // Lenient like the historical helper: an unset or unparsable ID selects
        // library `0` (the locally logged-in user) and unknown types mean `users`.
        let library_id = std::env::var("ZOTERO_LIBRARY_ID").ok().and_then(|id| id.parse().ok()).unwrap_or(0);
        let library_type = match std::env::var("ZOTERO_LIBRARY_TYPE").unwrap_or_default().to_lowercase().as_str() {
            "group" | "groups" => LibraryType::Groups,
            _ => LibraryType::Users,
        };

        Ok(ZoteroConfig {
            local_base_url,
            web_base_url,
            api_key,
            library: LibraryIdentity::new(library_type, library_id),
        })
    }
    pub use crate::zotero::client::{
        Client, ClientPolicies, ClientPolicy, RequestClass, Source, local_policy, remote_policy,
    };
    pub use crate::zotero::contracts::{
        AttachmentOperation, CollectionOperation, ItemOperation, WriteError, WriteOptions, WriteOutcome,
        WriteOutcomeStatus, WriteResult,
    };
    pub use crate::zotero::contracts::{ReadError, VersionedResponse};
    pub use crate::zotero::driver::{
        LocalClient, ReadCapable, RemoteClient, SelectedReadService, SelectedWriteService, TransportEnablement,
        WriteBackend, WriteCapable, ZoteroDriver,
    };

    /// How to make the local write tests run, printed when they skip.
    pub const LOCAL_WRITE_SKIP_HINT: &str = "Approve Laboro once on the test profile: run `laboro zotero authorize` \
                                             with Zotero running and choose \"Always Allow\".";

    /// Local write access of the live write tests: a driver writing only through the local API of
    /// the running Zotero (never the web API, never Zotero's authorization prompt), plus the local
    /// transport and stored key for the fixture client. The key must never be printed.
    pub struct LocalWriteAccess {
        pub driver: ZoteroDriver,
        pub client: Client,
        pub api_key: String,
        pub config: ZoteroConfig,
    }

    /// Local write access when Zotero runs with a local write API and a key for its server ID is
    /// stored (keys live in `<cache_dir>/zotero-local-keys.json` of the default configuration);
    /// otherwise why the local write tests skip.
    pub async fn local_write_access() -> Result<LocalWriteAccess, String> {
        let config = zotero_config_from_default_env().map_err(|error| error.to_string())?;
        let resolved = crate::config::load(crate::config::ConfigSource::Default)
            .map_err(|error| format!("the configuration does not load: {error}"))?;
        let keys = crate::zotero::local_write::LocalKeyStore::new(&resolved.storage().cache_dir);
        let enablement = TransportEnablement {
            local: true,
            remote: false,
        };
        let driver = ZoteroDriver::new(&config, enablement)
            .await
            .map_err(|error| error.to_string())?
            .with_local_writes(keys)
            .with_write_backend(WriteBackend::Local)
            .without_local_prompt();
        match driver.local_key_stored().await {
            Some(true) => {}
            Some(false) => {
                return Err(format!("no local API key is stored for the running Zotero. {LOCAL_WRITE_SKIP_HINT}"));
            }
            None => {
                return Err(
                    "Zotero is not running with a local write API (Zotero 10 or later, local API enabled).".to_owned()
                );
            }
        }
        let (client, api_key) = driver
            .local_fixture_access()
            .await
            .ok_or_else(|| format!("the local key is not readable. {LOCAL_WRITE_SKIP_HINT}"))?;
        Ok(LocalWriteAccess {
            driver,
            client,
            api_key,
            config,
        })
    }
    pub use crate::zotero::generated::zotero_web;
    pub use crate::zotero::indexing_source::{LibraryIdentity, LibraryType, ServerId};
    pub use crate::zotero::service::ZoteroService;
    pub use serde_json;

    /// The translator client of the metadata-translation tests (no answer cache).
    fn translator(translator_url: &str) -> anyhow::Result<crate::zotero::translation::client::TranslatorClient> {
        let config = crate::zotero::translation::TranslatorConfig {
            base_url: translator_url.parse().context("translator URL")?,
            timeout: std::time::Duration::from_secs(60),
            concurrency: 1,
        };
        Ok(crate::zotero::translation::client::TranslatorClient::new(&config)?)
    }

    /// Runs the `zotero_lookup_identifier` operation (`add` writes; without local writes enabled
    /// on `driver`, through the web API) and returns `{results, source, warnings}`.
    pub async fn translation_lookup(
        driver: &ZoteroDriver,
        translator_url: &str,
        identifiers: Vec<String>,
        add: bool,
        collections: Vec<String>,
    ) -> anyhow::Result<serde_json::Value> {
        use crate::zotero::translation::operation;
        let translator = translator(translator_url)?;
        let catalog = operation::item_types(driver).await?;
        let request = operation::LookupRequest {
            identifiers,
            add,
            allow_duplicate: true,
            collections,
            tags: Vec::new(),
            refresh: true,
            scope: None,
        };
        let report = operation::lookup(driver, &translator, &catalog, &request, &|_| {}).await?;
        Ok(serde_json::json!({"results": report.results, "source": report.source, "warnings": report.warnings}))
    }

    /// The `data` of the items `laboro item list --item` selects with `items` (keys, citation keys
    /// or exact titles), in selection order.
    pub async fn list_items(driver: &ZoteroDriver, items: &[String]) -> anyhow::Result<Vec<serde_json::Value>> {
        let request = crate::zotero::listing::ListRequest {
            items,
            collections: &[],
            all: false,
        };
        Ok(crate::zotero::listing::list(driver, &request, |_| {}).await?)
    }

    /// Runs the `zotero_enrich_items` operation on items by key and returns
    /// `{results, source, warnings}`.
    pub async fn translation_enrich(
        driver: &ZoteroDriver,
        translator_url: &str,
        keys: &[&str],
        apply: bool,
    ) -> anyhow::Result<serde_json::Value> {
        use crate::zotero::translation::operation;
        let translator = translator(translator_url)?;
        let catalog = operation::item_types(driver).await?;
        let targets = keys
            .iter()
            .map(|key| operation::EnrichTarget {
                item: Some(crate::zotero::indexing_source::ItemSelector::parse(key)),
                identifier: None,
                label: (*key).to_owned(),
            })
            .collect();
        let request = operation::EnrichRequest {
            targets,
            apply,
            refresh: true,
            ..Default::default()
        };
        let report = operation::enrich(driver, &translator, &catalog, &request, None, &|_| {}).await?;
        Ok(serde_json::json!({"results": report.results, "source": report.source, "warnings": report.warnings}))
    }
}
