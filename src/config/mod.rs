//! The application-owned configuration capability.
//!
//! This is the sole configuration source reader in the application
//! (`application-configuration`): capability modules receive typed resolved
//! values and never parse TOML, inspect configuration CLI arguments, or read
//! configuration environment variables themselves. Loading follows a fixed
//! pipeline of deterministic stages: built-in defaults, platform-derived
//! defaults, one TOML file, documented allowlisted environment overrides,
//! then explicit CLI selection; followed by strict parsing, semantic
//! validation, reference resolution, and command-scoped secret resolution.
//! Configuration is immutable for the process lifetime once resolved.

pub(crate) mod grammar;
mod profiles;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use secrecy::SecretString;
use serde::Deserialize;
use thiserror::Error;

pub(crate) use self::grammar::McpTransport;
use self::grammar::{RootRaw, ZoteroRaw};
use crate::semantic::enrich::{ChatModel, EnrichmentConfig, Target, TargetConfig};
use crate::semantic::mineru::chunker::ChunkingConfig;
use crate::semantic::mineru::{MineruConfig, ParseTimeout};
use crate::semantic::profiles::{IndexConfig, Profiles, RetrievalConfig};
use crate::semantic::qdrant::QdrantConfig;
use crate::semantic::tags::{StateNames, TagsConfig};
use crate::semantic::usage::{Kind, PriceBook, Prices};
use crate::zotero::indexing_source::LibraryIdentity;
use crate::zotero::translation::TranslatorConfig;

// TODO: library_id="0" is a bit weird. How is it used later in the pipeline? <17-09-2026>

/// The annotated default configuration printed by `laboro config init`. Tests keep it equal to
/// the built-in defaults and naming every key of the grammar.
pub(crate) const SAMPLE_TOML: &str = include_str!("sample.toml");

/// Built-in default root (lowest precedence), written in the documented V1
/// grammar. Namespaces that are absent here stay absent unless a higher
/// source introduces them.
pub(crate) const DEFAULT_ROOT_TOML: &str = r#"
[zotero]
library_type = "users"
library_id = "0"
local_base_url = "http://localhost:23119/api/"
web_base_url = "https://api.zotero.org"
api_key_env = "ZOTERO_API_KEY"
write_backend = "auto"

[mineru]
url = "http://127.0.0.1:8000"
"#;

/// The configuration source selected by the caller. An explicit path must be
/// readable; a platform-default path is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigSource {
    Default,
    Explicit(PathBuf),
}

/// Structured configuration errors. Diagnostics carry field and
/// environment-variable names but never secret values.
#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("failed to read configuration file {path:?}: {error}")]
    SourceRead {
        path: PathBuf,
        /// Shown in the message, not chained, so the cause prints once.
        error: std::io::Error,
    },
    #[error("failed to parse configuration file {path:?}: {error}")]
    TomlParse {
        path: PathBuf,
        /// Shown in the message, not chained, so the cause prints once.
        error: toml::de::Error,
    },
    #[error("unknown or invalid configuration field: {message}")]
    InvalidField {
        message: String,
    },
    /// A key an earlier release accepted.
    #[error("{key}: removed in {version}; {action}")]
    RemovedField {
        key: String,
        version: &'static str,
        action: &'static str,
    },
    #[error("invalid configuration: {message}")]
    InvalidCrossField {
        message: String,
    },
}

impl ConfigError {
    fn from_toml(path: &Path, error: toml::de::Error) -> Self {
        // toml surfaces unknown fields inside deserialization errors; keep
        // the strict variant distinction required by the error taxonomy.
        // TODO: Consider adding the fields and the span here. It is exposed by the Error struct. <17-09-2026>
        if error.message().contains("unknown field") {
            ConfigError::InvalidField {
                message: error.message().to_owned(),
            }
        } else {
            ConfigError::TomlParse {
                path: path.to_path_buf(),
                error,
            }
        }
    }
}

/// Immutable, resolved platform-derived storage locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedStorage {
    pub(crate) cache_dir: PathBuf,
}

/// Immutable resolved configuration for the process lifetime.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedConfig {
    zotero: ZoteroRaw,
    storage: ResolvedStorage,
    mcp: McpConfig,
    mineru: MineruConfig,
    chunking: ChunkingConfig,
    profiles: Profiles,
    /// `[models.*]`, by name.
    models: BTreeMap<String, ChatModel>,
    enrichment: Option<EnrichmentConfig>,
    qdrant: QdrantConfig,
    translator: TranslatorConfig,
    tags: TagsConfig,
    usage: UsageConfig,
}

/// Resolved `[usage]` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageConfig {
    /// Whether `<cache_dir>/usage.jsonl` is written.
    pub(crate) log: bool,
}

/// Resolved `[mcp]` settings: how `laboro mcp` is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpConfig {
    pub(crate) transport: McpTransport,
    /// A loopback address; HTTP only.
    pub(crate) bind: SocketAddr,
    /// The endpoint path; HTTP only.
    pub(crate) path: String,
    /// The most characters one content response returns; longer content is continued by offset.
    pub(crate) max_response_chars: usize,
    /// Whether every tool call and resource read is logged to `<cache_dir>/mcp-calls.jsonl`.
    pub(crate) log_calls: bool,
}

impl McpConfig {
    /// Applies `laboro mcp --transport` and `--bind`, which take precedence over `[mcp]`. A bind
    /// address needs the HTTP transport and is held to the same loopback rule as the configuration.
    pub(crate) fn with_overrides(
        self,
        transport: Option<McpTransport>,
        bind: Option<SocketAddr>,
    ) -> Result<Self, ConfigError> {
        let transport = transport.unwrap_or(self.transport);
        let bind = match bind {
            Some(_) if transport == McpTransport::Stdio => {
                return Err(ConfigError::InvalidCrossField {
                    message: "--bind needs the HTTP transport: add --transport http or set [mcp].transport = \"http\""
                        .to_owned(),
                });
            }
            Some(bind) => loopback_bind("--bind", bind)?,
            None => self.bind,
        };
        Ok(Self {
            transport,
            bind,
            path: self.path,
            max_response_chars: self.max_response_chars,
            log_calls: self.log_calls,
        })
    }
}

impl ResolvedConfig {
    /// Resolved canonical library identity for curated records.
    pub(crate) fn library_identity(&self) -> LibraryIdentity {
        LibraryIdentity::new(self.zotero.library_type, self.zotero.library_id)
    }

    #[cfg(test)]
    pub(crate) fn zotero(&self) -> &ZoteroRaw {
        &self.zotero
    }

    /// Where Zotero writes go (`[zotero].write_backend`); the command line may override it.
    pub(crate) fn zotero_write_backend(&self) -> crate::zotero::driver::WriteBackend {
        self.zotero.write_backend
    }

    pub(crate) fn storage(&self) -> &ResolvedStorage {
        &self.storage
    }

    /// Resolved `[mcp]` settings.
    pub(crate) fn mcp(&self) -> McpConfig {
        self.mcp.clone()
    }

    /// Resolved MinerU server settings.
    pub(crate) fn mineru(&self) -> MineruConfig {
        self.mineru.clone()
    }

    /// Resolved `[chunking]` settings.
    pub(crate) fn chunking(&self) -> ChunkingConfig {
        self.chunking.clone()
    }

    /// Resolves the optional MinerU bearer key. A configured `api_key_env`
    /// naming an unset or empty variable is an error naming the variable
    /// (never a value).
    pub(crate) fn mineru_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        required_secret("mineru.api_key_env", self.mineru.api_key_env.as_deref())
    }

    /// The resolved `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[rerankers.*]` and `[retrieval]`.
    pub(crate) fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// The configured indexes, selected by name (all when `names` is empty). Indexing needs one.
    pub(crate) fn indexes(&self, names: &[String]) -> Result<Vec<IndexConfig>, ConfigError> {
        if self.profiles.indexes.is_empty() {
            return Err(ConfigError::InvalidCrossField {
                message: "no index is configured: declare [embeddings.NAME], [vectors.NAME] and [indexes.NAME] \
                          (`laboro config init` prints an example)"
                    .to_owned(),
            });
        }
        if let Some(unknown) = names.iter().find(|name| !self.profiles.indexes.contains_key(*name)) {
            return Err(ConfigError::InvalidCrossField {
                message: format!(
                    "--index {unknown:?} is not a configured index ({})",
                    self.profiles.indexes.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            });
        }
        Ok(self
            .profiles
            .indexes
            .values()
            .filter(|index| names.is_empty() || names.contains(&index.name))
            .cloned()
            .collect())
    }

    /// `[retrieval]`; searching needs an index and a profile.
    pub(crate) fn retrieval(&self) -> Result<&RetrievalConfig, ConfigError> {
        self.profiles.retrieval.as_ref().ok_or_else(|| ConfigError::InvalidCrossField {
            message: "semantic search needs an index and a retrieval profile: declare [indexes.NAME] and \
                      [retrieval.NAME] with [retrieval].default (`laboro config init` prints an example)"
                .to_owned(),
        })
    }

    /// Resolves the optional bearer key of `[embeddings.NAME]` (see [`Self::mineru_api_key`]).
    pub(crate) fn embedding_api_key(&self, name: &str) -> Result<Option<SecretString>, ConfigError> {
        let env = self.profiles.embeddings.get(name).and_then(|endpoint| endpoint.api_key_env.as_deref());
        required_secret(&format!("embeddings.{name}.api_key_env"), env)
    }

    /// Resolves the optional bearer key of `[rerankers.NAME]` (see [`Self::mineru_api_key`]).
    pub(crate) fn reranker_api_key(&self, name: &str) -> Result<Option<SecretString>, ConfigError> {
        let env = self.profiles.rerankers.get(name).and_then(|reranker| reranker.api_key_env.as_deref());
        required_secret(&format!("rerankers.{name}.api_key_env"), env)
    }

    /// The `[enrichment.*]` targets; `None` without any (enrichment disabled).
    pub(crate) fn enrichment(&self) -> Option<EnrichmentConfig> {
        self.enrichment.clone()
    }

    /// Resolves the bearer keys of the models the enrichment targets use, by model name; models
    /// without `api_key_env` have none (see [`Self::mineru_api_key`]).
    pub(crate) fn enrichment_api_keys(&self) -> Result<BTreeMap<String, SecretString>, ConfigError> {
        let mut keys = BTreeMap::new();
        for (name, model) in self.enrichment.iter().flat_map(EnrichmentConfig::models) {
            if let Some(key) = required_secret(&format!("models.{name}.api_key_env"), model.api_key_env.as_deref())? {
                keys.insert(name.to_owned(), key);
            }
        }
        Ok(keys)
    }

    pub(crate) fn qdrant(&self) -> QdrantConfig {
        self.qdrant.clone()
    }

    /// Resolved `[tags]` settings.
    pub(crate) fn tags(&self) -> &TagsConfig {
        &self.tags
    }

    /// Resolved `[translator]` settings.
    pub(crate) fn translator(&self) -> TranslatorConfig {
        self.translator.clone()
    }

    /// The usage log, `<cache_dir>/usage.jsonl`, unless `[usage].log` is false.
    pub(crate) fn usage_log(&self) -> Option<crate::semantic::usage_log::UsageLog> {
        self.usage.log.then(|| crate::semantic::usage_log::UsageLog::new(&self.storage.cache_dir))
    }

    /// The configured prices of every endpoint, by kind and name, in US dollars.
    pub(crate) fn price_book(&self) -> PriceBook {
        let mut prices = BTreeMap::new();
        for (name, endpoint) in &self.profiles.embeddings {
            prices.insert((Kind::Embedding, name.clone()), (endpoint.model.clone(), endpoint.prices));
        }
        for (name, reranker) in &self.profiles.rerankers {
            prices.insert((Kind::Rerank, name.clone()), (reranker.model.clone(), reranker.prices));
        }
        for (name, model) in &self.models {
            prices.insert((Kind::Enrichment, name.clone()), (model.model.clone(), model.prices));
        }
        PriceBook {
            prices,
        }
    }

    /// Resolves the optional Qdrant API key (see [`Self::mineru_api_key`]).
    pub(crate) fn qdrant_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        required_secret("qdrant.api_key_env", self.qdrant.api_key_env.as_deref())
    }

    /// Resolves the Zotero remote API key lazily for commands that construct
    /// Zotero services. Unset or empty secret references resolve to no
    /// remote API key. Values never surface in errors or debug output.
    pub(crate) fn zotero_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        resolve_secret("zotero.api_key", &self.zotero.api_key_env, |name| std::env::var(name))
    }

    /// Composes the typed Zotero capability value from the resolved
    /// configuration and an already-resolved API key (the Zotero capability
    /// never reads configuration sources itself).
    pub(crate) fn zotero_capability_value(&self, api_key: Option<String>) -> crate::zotero::config::ZoteroConfig {
        crate::zotero::config::ZoteroConfig {
            local_base_url: self.zotero.local_base_url.clone(),
            web_base_url: self.zotero.web_base_url.clone(),
            api_key,
            library: self.library_identity(),
        }
    }
}

/// Resolves a credential environment reference. An unset or empty value
/// resolves to no secret (the optional Zotero convention). The lookup is
/// injectable so tests need not mutate the process environment.
fn resolve_secret(
    field: &str,
    env_var: &str,
    lookup: impl FnOnce(&str) -> Result<String, std::env::VarError>,
) -> Result<Option<SecretString>, ConfigError> {
    match lookup(env_var) {
        Ok(value) if !value.is_empty() => Ok(Some(SecretString::from(value))),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        // `VarError::NotUnicode` displays the raw value, so it must not be formatted into the message.
        Err(std::env::VarError::NotUnicode(_)) => Err(ConfigError::InvalidCrossField {
            message: format!("secret reference {field}: environment variable {env_var} is not valid unicode"),
        }),
    }
}

/// Resolves an optional credential reference that must be set when named.
fn required_secret(field: &str, env_var: Option<&str>) -> Result<Option<SecretString>, ConfigError> {
    let Some(name) = env_var else {
        return Ok(None);
    };
    resolve_secret(field, name, |name| std::env::var(name))?.map(Some).ok_or_else(|| ConfigError::InvalidCrossField {
        message: format!("{field}: environment variable {name} is not set"),
    })
}

/// The directory name under the XDG, platform configuration and platform cache roots.
const APP_DIR: &str = "laboro";

/// Selects the directory holding `config.toml`; when set, no other location is searched.
pub(crate) const CONFIG_DIR_ENV: &str = "LABORO_CONFIG_DIR";

/// Overrides `[storage].cache_dir` and the platform cache directory.
pub(crate) const CACHE_DIR_ENV: &str = "LABORO_CACHE_DIR";

/// Configuration file candidates in discovery order: `$XDG_CONFIG_HOME/laboro/config.toml`
/// (`~/.config/laboro/config.toml` when unset or empty), then the platform configuration directory
/// (`~/Library/Application Support/laboro/config.toml` on macOS). Duplicates are dropped.
pub(crate) fn config_candidates() -> Vec<PathBuf> {
    if let Some(dir) = config_dir_override() {
        return vec![dir.join("config.toml")];
    }
    let base = BaseDirs::new();
    candidates_from(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        base.as_ref().map(BaseDirs::home_dir),
        base.as_ref().map(BaseDirs::config_dir),
    )
}

/// The directory `LABORO_CONFIG_DIR` selects, made absolute against the current directory.
pub(crate) fn config_dir_override() -> Option<PathBuf> {
    non_empty_dir(std::env::var_os(CONFIG_DIR_ENV))
}

fn non_empty_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let dir = PathBuf::from(value.filter(|value| !value.is_empty())?);
    Some(std::path::absolute(&dir).unwrap_or(dir))
}

fn candidates_from(xdg_config_home: Option<PathBuf>, home: Option<&Path>, platform: Option<&Path>) -> Vec<PathBuf> {
    // The XDG spec ignores relative values of XDG_CONFIG_HOME.
    let xdg = xdg_config_home.filter(|dir| dir.is_absolute()).or_else(|| home.map(|home| home.join(".config")));
    let mut out: Vec<PathBuf> = Vec::new();
    for root in [xdg.as_deref(), platform].into_iter().flatten() {
        let path = root.join(APP_DIR).join("config.toml");
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// The configuration file discovery selects: the first existing candidate.
pub(crate) fn discovered_config_path() -> Option<PathBuf> {
    config_candidates().into_iter().find(|path| path.is_file())
}

/// Resolves storage locations: explicit values, else platform defaults with
/// the platform cache directory.
fn resolve_storage(
    raw: Option<&grammar::StorageRaw>,
    cache_root: Option<&Path>,
) -> Result<ResolvedStorage, ConfigError> {
    let unavailable = || ConfigError::InvalidCrossField {
        message: "platform directories unavailable; set [storage].cache_dir explicitly".to_owned(),
    };
    let cache_dir = match raw.and_then(|storage| storage.cache_dir.as_deref()) {
        Some(path) => PathBuf::from(path),
        None => cache_root.ok_or_else(unavailable)?.join(APP_DIR),
    };
    Ok(ResolvedStorage {
        cache_dir,
    })
}

/// Recursively merges one TOML table over another (scalars replace, tables
/// recurse), implementing deterministic source precedence.
fn apply_overlay(value: &mut toml::Value, overlay: toml::Value) {
    match (value, overlay) {
        (toml::Value::Table(target), toml::Value::Table(source)) => {
            for (key, overlay_value) in source {
                match target.get_mut(&key) {
                    Some(existing) if existing.is_table() && overlay_value.is_table() => {
                        apply_overlay(existing, overlay_value);
                    }
                    _ => {
                        target.insert(key, overlay_value);
                    }
                }
            }
        }
        (target, source) => {
            *target = source;
        }
    }
}

/// The documented allowlisted environment overrides (V1 is Zotero-only; all
/// other credentials and settings come from defaults, TOML, or CLI options),
/// as `(variable, [zotero] key)` pairs.
const ENV_OVERRIDES: [(&str, &str); 4] = [
    ("ZOTERO_LOCAL_BASE_URL", "local_base_url"),
    ("ZOTERO_WEB_BASE_URL", "web_base_url"),
    ("ZOTERO_LIBRARY_ID", "library_id"),
    ("ZOTERO_LIBRARY_TYPE", "library_type"),
];

/// Builds the environment overlay table. Unset or empty values resolve as
/// absent, not as empty overrides; the strict deserializer parses the decimal
/// library id, so every value is stored as a string.
fn env_overlay(env: &[(String, String)]) -> toml::Value {
    let zotero: toml::Table = ENV_OVERRIDES
        .into_iter()
        .filter_map(|(variable, key)| {
            let (_, value) = env.iter().find(|(name, _)| name == variable)?;
            (!value.is_empty()).then(|| (key.to_owned(), toml::Value::String(value.clone())))
        })
        .collect();
    let mut root = toml::Table::from_iter([("zotero".to_owned(), toml::Value::Table(zotero))]);
    if let Some((_, dir)) = env.iter().find(|(name, value)| name == CACHE_DIR_ENV && !value.is_empty()) {
        let storage = toml::Table::from_iter([("cache_dir".to_owned(), toml::Value::String(dir.clone()))]);
        root.insert("storage".to_owned(), toml::Value::Table(storage));
    }
    toml::Value::Table(root)
}

/// Parses the built-in TOML defaults; a parse failure would be a build-time
/// grammar regression surfaced as a configuration error.
fn parse_default_root() -> Result<toml::Value, ConfigError> {
    toml::from_str(DEFAULT_ROOT_TOML).map_err(|err| ConfigError::InvalidCrossField {
        message: format!("built-in default configuration is invalid: {err}"),
    })
}

/// Full pipeline for one in-memory TOML source (used by load and tests).
/// The pathed source is either the explicit `--config` file or, when
/// discovered, the platform-default file that was found on disk.
fn load_from_sources(source: Option<(&Path, &str)>, env: &[(String, String)]) -> Result<ResolvedConfig, ConfigError> {
    let mut merged = parse_default_root()?;
    if let Some((path, text)) = source {
        let overlay: toml::Value = toml::from_str(text).map_err(|err| ConfigError::from_toml(path, err))?;
        apply_overlay(&mut merged, overlay);
    }
    apply_overlay(&mut merged, env_overlay(env));
    if let Some((key, version, action)) = grammar::removed_key(&merged) {
        return Err(ConfigError::RemovedField {
            key,
            version,
            action,
        });
    }

    let raw = RootRaw::deserialize(merged)
        .map_err(|err| ConfigError::from_toml(source.map_or(Path::new("<platform-default>"), |(path, _)| path), err))?;

    let zotero = validate_zotero(raw.zotero.clone())?;
    let storage = resolve_storage(raw.storage.as_ref(), BaseDirs::new().as_ref().map(BaseDirs::cache_dir))?;
    let mcp = validate_mcp(raw.mcp.unwrap_or_default())?;
    let mineru = validate_mineru(raw.mineru)?;
    let chunking_raw = raw.chunking.unwrap_or_default();
    let chunking = validate_chunking(chunking_raw.clone())?;
    let profiles = profiles::resolve(
        profiles::ProfilesRaw {
            embeddings: raw.embeddings,
            vectors: raw.vectors,
            indexes: raw.indexes,
            rerankers: raw.rerankers,
            retrieval: raw.retrieval,
        },
        &chunking_raw,
    )?;
    let models = raw
        .models
        .into_iter()
        .map(|(name, model)| Ok((name.clone(), validate_model(name, model)?)))
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let enrichment = validate_enrichment(raw.enrichment.unwrap_or_default(), &models)?;
    let qdrant = validate_qdrant(raw.qdrant.unwrap_or_default())?;
    let translator = validate_translator(raw.translator.unwrap_or_default())?;
    let tags = validate_tags(raw.tags.unwrap_or_default())?;
    let usage = validate_usage(raw.usage.unwrap_or_default());

    Ok(ResolvedConfig {
        zotero,
        storage,
        mcp,
        mineru,
        chunking,
        profiles,
        models,
        enrichment,
        qdrant,
        translator,
        tags,
        usage,
    })
}

/// The profiles the sample configuration resolves to, for tests outside this module.
#[cfg(test)]
pub(crate) fn sample_profiles() -> Profiles {
    load_from_sources(Some((Path::new("sample.toml"), SAMPLE_TOML)), &[]).expect("the sample resolves").profiles
}

/// Resolves one TOML source without the environment, for tests outside this module.
#[cfg(test)]
pub(crate) fn load_text(text: &str) -> Result<ResolvedConfig, ConfigError> {
    load_from_sources(Some((Path::new("<test>"), text)), &[])
}

/// Loads and resolves configuration from the given source. Called once per
/// process at startup; configuration is immutable afterwards.
pub(crate) fn load(source: ConfigSource) -> Result<ResolvedConfig, ConfigError> {
    match source {
        ConfigSource::Explicit(path) => {
            let text = std::fs::read_to_string(&path).map_err(|err| ConfigError::SourceRead {
                path: path.clone(),
                error: err,
            })?;
            load_from_sources(Some((path.as_path(), text.as_str())), &current_env())
        }
        ConfigSource::Default => {
            // No discovered file is accepted; a discovered one is a validated overlay.
            let default_path = discovered_config_path();
            let default_text = match &default_path {
                Some(path) => Some(std::fs::read_to_string(path).map_err(|err| ConfigError::SourceRead {
                    path: path.clone(),
                    error: err,
                })?),
                None => None,
            };
            let source_pair = default_path.as_deref().zip(default_text.as_deref());
            load_from_sources(source_pair, &current_env())
        }
    }
}

fn current_env() -> Vec<(String, String)> {
    ENV_OVERRIDES
        .into_iter()
        .map(|(variable, _)| variable)
        .chain([CACHE_DIR_ENV])
        .filter_map(|variable| std::env::var(variable).ok().map(|value| (variable.to_owned(), value)))
        .collect()
}

// --- validation stages ---

fn validate_zotero(raw: ZoteroRaw) -> Result<ZoteroRaw, ConfigError> {
    let field = |message: String| ConfigError::InvalidCrossField {
        message,
    };
    for (name, url) in [("zotero.local_base_url", &raw.local_base_url), ("zotero.web_base_url", &raw.web_base_url)] {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(field(format!("{name} must be http(s)")));
        }
    }
    if raw.api_key_env.is_empty() {
        return Err(field("zotero.api_key_env must be non-empty".to_owned()));
    }
    Ok(raw)
}

/// Upper bound of every `concurrency` key.
const MAX_CONCURRENCY: usize = 64;

fn validate_mineru(raw: grammar::MineruRaw) -> Result<MineruConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    if !matches!(raw.url.scheme(), "http" | "https") {
        return Err(field("mineru.url must be http(s)"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("mineru.api_key_env must be non-empty when set"));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(field("mineru.concurrency must be between 1 and 64"));
    }
    if raw.parse_timeout.per_page == 0 || raw.parse_timeout.minimum == 0 {
        return Err(field("mineru.parse_timeout.per_page and minimum must be positive"));
    }
    if raw.poll_interval_ms == 0 {
        return Err(field("mineru.poll_interval_ms must be positive"));
    }
    Ok(MineruConfig {
        url: raw.url,
        api_key_env: raw.api_key_env,
        tier: raw.tier.unwrap_or_default(),
        ocr_mode: raw.ocr_mode,
        parse_timeout: ParseTimeout {
            per_page: std::time::Duration::from_secs(raw.parse_timeout.per_page),
            minimum: std::time::Duration::from_secs(raw.parse_timeout.minimum),
        },
        concurrency: raw.concurrency,
        poll_interval: std::time::Duration::from_millis(raw.poll_interval_ms),
    })
}

fn validate_chunking(raw: grammar::ChunkingRaw) -> Result<ChunkingConfig, ConfigError> {
    let field = |message: String| ConfigError::InvalidCrossField {
        message,
    };
    if raw.drop.iter().any(String::is_empty) {
        return Err(field("chunking.drop entries must be non-empty block type names".to_owned()));
    }
    if raw.min_chars == 0 || raw.min_chars >= raw.target_chars {
        return Err(field("chunking.min_chars must be positive and less than chunking.target_chars".to_owned()));
    }
    if raw.target_chars > raw.max_chars {
        return Err(field(format!(
            "chunking.target_chars ({}) must not exceed chunking.max_chars ({})",
            raw.target_chars, raw.max_chars
        )));
    }
    let mut drop = raw.drop;
    drop.sort();
    drop.dedup();
    Ok(ChunkingConfig {
        drop,
        bibliography: raw.bibliography,
        target_chars: raw.target_chars,
        max_chars: raw.max_chars,
        min_chars: raw.min_chars,
    })
}

const DEFAULT_MODEL_BASE_URL: &str = "http://localhost:11434/v1";
/// Characters of section text sent with a chunk for its context note.
const DEFAULT_CONTEXT_WINDOW_CHARS: usize = 6000;
/// Characters of text around an element sent with it for its description.
const DEFAULT_ELEMENT_WINDOW_CHARS: usize = 1500;
/// Characters of section text one context note covers.
const DEFAULT_REGION_CHARS: usize = 3200;
const DEFAULT_QDRANT_URL: &str = "http://localhost:6334";
/// Qdrant's REST port: `[qdrant].rest_url` defaults to the gRPC URL's host on it.
const DEFAULT_QDRANT_REST_PORT: u16 = 6333;

fn validate_model(name: String, raw: grammar::ModelRaw) -> Result<ChatModel, ConfigError> {
    profiles::check_name("models", &name)?;
    let field = |key: &str, message: &str| ConfigError::InvalidCrossField {
        message: format!("models.{name}.{key} {message}"),
    };
    let base_url = match raw.base_url {
        Some(url) => url,
        None => DEFAULT_MODEL_BASE_URL.parse().map_err(|_| field("base_url", "built-in default is invalid"))?,
    };
    if !matches!(base_url.scheme(), "http" | "https") {
        return Err(field("base_url", "must be http(s)"));
    }
    if raw.model.id.is_empty() {
        return Err(field("model", "must be non-empty"));
    }
    if raw.model.cache_as.as_deref().is_some_and(str::is_empty) {
        return Err(field("model.cache_as", "must be non-empty when set"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("api_key_env", "must be non-empty when set"));
    }
    if raw.reasoning_effort.as_deref().is_some_and(str::is_empty) {
        return Err(field("reasoning_effort", "must be non-empty when set"));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(field("concurrency", &format!("must be between 1 and {MAX_CONCURRENCY}")));
    }
    if raw.timeout_seconds == 0 {
        return Err(field("timeout_seconds", "must be positive"));
    }
    if raw.max_output_tokens == 0 {
        return Err(field("max_output_tokens", "must be positive"));
    }
    let prices = raw.price.unwrap_or_default();
    let key = |part: &str| format!("models.{name}.price.{part}");
    Ok(ChatModel {
        prices: Prices {
            per_million_input_tokens: price(&key("input"), prices.input)?,
            per_million_output_tokens: price(&key("output"), prices.output)?,
            per_million_cached_input_tokens: price(&key("cached"), prices.cached)?,
            per_million_cache_write_tokens: price(&key("cache_write"), prices.cache_write)?,
            ..Prices::default()
        },
        name,
        base_url,
        model: raw.model.id,
        cache_as: raw.model.cache_as,
        api_key_env: raw.api_key_env,
        vision: raw.vision,
        reasoning_effort: raw.reasoning_effort,
        max_output_tokens: raw.max_output_tokens,
        concurrency: raw.concurrency,
        timeout: std::time::Duration::from_secs(raw.timeout_seconds),
    })
}

/// The `[enrichment.TARGET]` tables, each naming a defined model; `None` without any. `figures`
/// needs a model with `vision = true`.
fn validate_enrichment(
    raw: grammar::EnrichmentRaw,
    models: &BTreeMap<String, ChatModel>,
) -> Result<Option<EnrichmentConfig>, ConfigError> {
    let tables = [
        (Target::Context, raw.context, DEFAULT_CONTEXT_WINDOW_CHARS),
        (Target::Equations, raw.equations, DEFAULT_ELEMENT_WINDOW_CHARS),
        (Target::Figures, raw.figures, DEFAULT_ELEMENT_WINDOW_CHARS),
        (Target::Tables, raw.tables, DEFAULT_ELEMENT_WINDOW_CHARS),
    ];
    let mut targets = BTreeMap::new();
    for (target, table, default_window) in tables {
        let Some(table) = table else {
            continue;
        };
        let key = format!("enrichment.{}", target.as_str());
        let invalid = |message: String| ConfigError::InvalidCrossField {
            message,
        };
        let model = models.get(&table.model).ok_or_else(|| {
            invalid(format!("{key}.model names {:?}, which is not a defined [models.NAME]", table.model))
        })?;
        if target == Target::Figures && !model.vision {
            return Err(invalid(format!(
                "{key} sends images, but [models.{}] does not declare `vision = true`",
                model.name
            )));
        }
        let window_chars = table.window_chars.unwrap_or(default_window);
        if window_chars == 0 {
            return Err(invalid(format!("{key}.window_chars must be positive")));
        }
        if target != Target::Context && table.region_chars.is_some() {
            return Err(invalid(format!("{key}.region_chars applies only to enrichment.context")));
        }
        let region_chars = table.region_chars.unwrap_or(DEFAULT_REGION_CHARS);
        if region_chars == 0 {
            return Err(invalid(format!("{key}.region_chars must be positive")));
        }
        targets.insert(
            target,
            TargetConfig {
                model: model.clone(),
                window_chars,
                region_chars,
            },
        );
    }
    Ok((!targets.is_empty()).then_some(EnrichmentConfig {
        targets,
    }))
}

/// Checks an optional price: a finite, non-negative number.
pub(super) fn price(key: &str, value: Option<f64>) -> Result<Option<f64>, ConfigError> {
    match value {
        Some(price) if !price.is_finite() || price < 0.0 => Err(ConfigError::InvalidCrossField {
            message: format!("{key} must be a non-negative number"),
        }),
        value => Ok(value),
    }
}

fn validate_usage(raw: grammar::UsageRaw) -> UsageConfig {
    UsageConfig {
        log: raw.log,
    }
}

fn validate_qdrant(raw: grammar::QdrantRaw) -> Result<QdrantConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    let url = match raw.url {
        Some(url) => url,
        None => DEFAULT_QDRANT_URL.parse().map_err(|_| field("built-in qdrant.url is invalid"))?,
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err(field("qdrant.url must be http(s)"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("qdrant.api_key_env must be non-empty when set"));
    }
    let rest_url = match raw.rest_url {
        Some(rest_url) => rest_url,
        None => {
            let mut rest_url = url.clone();
            rest_url.set_path("/");
            rest_url.set_port(Some(DEFAULT_QDRANT_REST_PORT)).map_err(|()| field("qdrant.url needs a host"))?;
            rest_url
        }
    };
    if !matches!(rest_url.scheme(), "http" | "https") {
        return Err(field("qdrant.rest_url must be http(s)"));
    }
    Ok(QdrantConfig {
        url,
        rest_url,
        api_key_env: raw.api_key_env,
    })
}

/// The MCP server has no authentication yet, so it may only listen where other machines cannot
/// reach it.
fn loopback_bind(key: &str, bind: SocketAddr) -> Result<SocketAddr, ConfigError> {
    if bind.ip().is_loopback() {
        return Ok(bind);
    }
    Err(ConfigError::InvalidCrossField {
        message: format!(
            "{key} = {bind} is not a loopback address: remote access to the MCP server needs authentication, which \
             Laboro does not support yet; bind 127.0.0.1 or [::1]"
        ),
    })
}

/// `[mcp].max_response_chars` when unset.
pub(crate) const DEFAULT_MAX_RESPONSE_CHARS: usize = 20_000;

/// The smallest `[mcp].max_response_chars`: room for a section heading, some text and a notice.
const MIN_RESPONSE_CHARS: usize = 1000;

fn validate_mcp(raw: grammar::McpRaw) -> Result<McpConfig, ConfigError> {
    let bind = loopback_bind("mcp.bind", raw.bind)?;
    let segment =
        |segment: &str| !segment.is_empty() && segment.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c));
    let path_ok = raw.path == "/" || raw.path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(segment));
    if !path_ok {
        return Err(ConfigError::InvalidCrossField {
            message: "mcp.path must be `/` followed by segments of letters, digits, `-`, `.`, `_` or `~`".to_owned(),
        });
    }
    if raw.max_response_chars < MIN_RESPONSE_CHARS {
        return Err(ConfigError::InvalidCrossField {
            message: format!(
                "mcp.max_response_chars must be at least {MIN_RESPONSE_CHARS}, got {}",
                raw.max_response_chars
            ),
        });
    }
    Ok(McpConfig {
        transport: raw.transport,
        bind,
        path: raw.path,
        max_response_chars: raw.max_response_chars,
        log_calls: raw.log_calls,
    })
}

fn validate_tags(raw: grammar::TagsRaw) -> Result<TagsConfig, ConfigError> {
    let names = StateNames {
        indexed: raw.indexed,
        reindex: raw.reindex,
        stale_metadata: raw.stale_metadata,
        not_indexed: raw.not_indexed,
        failed: raw.failed,
    };
    let all = [&raw.exclude, &names.indexed, &names.reindex, &names.stale_metadata, &names.not_indexed, &names.failed];
    let distinct: std::collections::BTreeSet<&str> = all.iter().map(|name| name.trim()).collect();
    if distinct.len() != all.len() || distinct.contains("") || all.iter().any(|name| name.contains(':')) {
        return Err(ConfigError::InvalidCrossField {
            message: "[tags]: the tag names must be distinct, non-empty and without `:`".to_owned(),
        });
    }
    Ok(TagsConfig {
        exclude: raw.exclude,
        states: raw.states,
        names,
    })
}

fn validate_translator(raw: grammar::TranslatorRaw) -> Result<TranslatorConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    let base_url = match raw.base_url {
        Some(url) => url,
        None => crate::zotero::translation::DEFAULT_BASE_URL
            .parse()
            .map_err(|_| field("built-in translator.base_url is invalid"))?,
    };
    if !matches!(base_url.scheme(), "http" | "https") {
        return Err(field("translator.base_url must be http(s)"));
    }
    if raw.timeout_seconds == 0 {
        return Err(field("translator.timeout_seconds must be at least 1"));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(field("translator.concurrency must be between 1 and 64"));
    }
    Ok(TranslatorConfig {
        base_url,
        timeout: std::time::Duration::from_secs(raw.timeout_seconds),
        concurrency: raw.concurrency,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zotero::indexing_source::LibraryType;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    fn ok(toml: Option<&str>, env_pairs: &[(&str, &str)]) -> ResolvedConfig {
        load_from_sources(toml.map(|text| (Path::new("<test>"), text)), &env(env_pairs))
            .expect("configuration should load")
    }

    #[test]
    fn zotero_write_backend_defaults_to_auto_and_takes_local_or_web() {
        use crate::zotero::driver::WriteBackend;
        for (value, backend) in
            [("auto", WriteBackend::Auto), ("local", WriteBackend::Local), ("web", WriteBackend::Web)]
        {
            let resolved = ok(Some(&format!("[zotero]\nwrite_backend = \"{value}\"\n")), &[]);
            assert_eq!(resolved.zotero_write_backend(), backend);
        }
        let error = load_from_sources(Some((Path::new("<test>"), "[zotero]\nwrite_backend = \"remote\"\n")), &[])
            .expect_err("unknown backend");
        assert!(error.to_string().contains("unknown variant `remote`"), "{error}");
    }

    #[test]
    fn rejects_unknown_fields_strictly() {
        let error = load_from_sources(Some((Path::new("<test>"), "[zotero]\nlibrary_typo = \"users\"\n")), &[])
            .expect_err("unknown field must fail");
        assert!(matches!(error, ConfigError::InvalidField { .. }));
        let message = format!("{error}");
        assert!(message.contains("unknown"), "message: {message}");
    }

    #[test]
    fn removed_keys_name_their_release_and_unknown_keys_stay_unknown() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let removed = with_base(
            "[retrieval]\ndefault = \"hybrid\"\n[retrieval.hybrid]\ndescription = \"d\"\nindex = \"main\"\n\
             prefetch = [{ vector = \"body\" }]\ngroup_by_item = true\n",
        );
        assert!(
            matches!(&removed, Err(ConfigError::RemovedField { key, .. }) if key == "retrieval.hybrid.group_by_item"),
            "{removed:?}"
        );
        assert!(
            matches!(load("[embedding]\nmodel = \"m\"\n"), Err(ConfigError::RemovedField { key, .. }) if key == "embedding")
        );
        assert!(matches!(load("[mineru]\ntimeout_seconds = 1\n"), Err(ConfigError::RemovedField { .. })));
        for unknown in ["[retrieval.hybrid]\ngroup_by_items = true\n", "[mineru]\ntimeout = 1\n", "[searches]\n"] {
            assert!(matches!(load(unknown), Err(ConfigError::InvalidField { .. })), "{unknown}");
        }
    }

    #[test]
    fn mineru_namespace_is_strict_and_validated() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let configured = load(
            "[mineru]\nurl = \"https://mineru.example:9000\"\ntier = \"basic\"\nocr_mode = \"ocr\"\n\
             api_key_env = \"MINERU_KEY\"\nparse_timeout = { per_page = 30 }\npoll_interval_ms = 250\n",
        )
        .expect("valid mineru namespace")
        .mineru();
        assert_eq!(configured.tier, crate::semantic::mineru::MineruTier::Basic);
        assert_eq!(configured.ocr_mode, crate::semantic::mineru::MineruOcrMode::Ocr);
        assert_eq!(configured.poll_interval, std::time::Duration::from_millis(250));
        assert_eq!(configured.parse_timeout.for_pages(100), std::time::Duration::from_secs(3000));

        load("[mineru]\nocr_mode = \"txt\"\n").expect("tier is optional");

        let tier = load("[mineru]\ntier = \"fast\"\n").expect_err("invalid tier");
        let message = tier.to_string();
        assert!(message.contains("flash") && message.contains("advanced"), "message: {message}");
        for bad in [
            "[mineru]\nextra_args = []\n",
            "[providers.mineru]\ntimeout_seconds = 1\n",
            "[mineru]\nurl = \"ftp://x\"\n",
            "[mineru]\nurl = \"not a url\"\n",
            "[mineru]\nocr_mode = \"fast\"\n",
            "[mineru]\nparse_timeout = { per_page = 0 }\n",
            "[mineru]\nparse_timeout = { per_page = 60, total = 600 }\n",
            "[mineru]\nconcurrency = 0\n",
            "[mineru]\nconcurrency = 65\n",
        ] {
            assert!(load(bad).is_err(), "{bad} must be rejected");
        }
        assert!(matches!(load("[mineru]\nextra_args = []\n"), Err(ConfigError::InvalidField { .. })));
    }

    /// A minimal valid profile setup: one endpoint, a dense and a bm25 chunk vector, a document
    /// vector, one index and one profile; `extra` is appended.
    const BASE: &str = "[embeddings.e]\nmodel = \"m\"\ndimensions = 4\n\
        [vectors.body]\ntype = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\n\
        [vectors.keywords]\ntype = \"bm25\"\nlevel = \"chunk\"\n\
        [vectors.paper]\ntype = \"dense\"\nlevel = \"document\"\nembedding = \"e\"\n\
        [indexes.main]\ncollection = \"c_main\"\nvectors = [\"body\", \"keywords\", \"paper\"]\n";

    fn with_base(extra: &str) -> Result<ResolvedConfig, ConfigError> {
        load_from_sources(Some((Path::new("<test>"), &format!("{BASE}{extra}"))), &[])
    }

    fn rejected(extra: &str, needles: &[&str]) {
        let message = with_base(extra).expect_err(extra).to_string();
        for needle in needles {
            assert!(message.contains(needle), "{extra}: {message:?} should name {needle:?}");
        }
    }

    #[test]
    fn a_model_is_an_id_or_an_id_with_a_cache_name() {
        let config = with_base(
            "[embeddings.hosted]\nmodel = { id = \"m:flex\", cache_as = \"m\" }\ndimensions = 4\n\
             [models.chat]\nbase_url = \"http://x\"\nmodel = { id = \"c\" }\n",
        )
        .expect("table forms");
        let hosted = &config.profiles().embeddings["hosted"];
        assert_eq!((hosted.model.as_str(), hosted.cache_as.as_deref()), ("m:flex", Some("m")));
        rejected("[embeddings.x]\nmodel = { id = \"m\", cache = \"m\" }\ndimensions = 4\n", &["cache"]);
        rejected("[embeddings.x]\nmodel = { id = \"m\", cache_as = \"\" }\ndimensions = 4\n", &["model.cache_as"]);
        rejected("[embeddings.x]\nmodel = 3\ndimensions = 4\n", &["model"]);
        rejected(
            "[rerankers.r]\nbase_url = \"http://x\"\nmodel = { id = \"r\", cache_as = \"r\" }\n",
            &["rerankers.r.model.cache_as", "not cached"],
        );
    }

    #[test]
    fn prices_and_the_usage_namespace_are_validated() {
        let priced = with_base(
            "[embeddings.e2]\nmodel = \"m2\"\ndimensions = 4\nprice = { input = 0.02 }\n\
             [rerankers.r]\nbase_url = \"http://x\"\nmodel = \"r\"\nprice = { searches = 2 }\n\
             [models.g]\nmodel = \"g\"\nprice = { input = 0.1, output = 0.4 }\n\
             [usage]\nlog = false\n",
        )
        .expect("prices");
        let book = priced.price_book();
        assert_eq!(book.prices(Kind::Embedding, "e2", "m2").and_then(|p| p.per_million_input_tokens), Some(0.02));
        assert_eq!(book.prices(Kind::Rerank, "r", "r").and_then(|p| p.per_thousand_searches), Some(2.0), "an integer");
        let enrichment = book.prices(Kind::Enrichment, "g", "g").expect("model prices");
        assert_eq!(enrichment.per_million_output_tokens, Some(0.4));
        let cached =
            with_base("[models.g]\nmodel = \"g\"\nprice = { input = 0.1, cached = 0.025, cache_write = 0.125 }\n")
                .expect("cache prices");
        let book = cached.price_book();
        let prices = book.prices(Kind::Enrichment, "g", "g").expect("model prices");
        assert_eq!(
            (prices.per_million_cached_input_tokens, prices.per_million_cache_write_tokens),
            (Some(0.025), Some(0.125))
        );
        assert!(priced.usage_log().is_none(), "log = false");

        for (bad, needle) in [
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nprice = { input = -1 }\n", "embeddings.e2.price.input"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nprice = { input = nan }\n", "embeddings.e2.price.input"),
            (
                "[rerankers.r]\nbase_url = \"http://x\"\nmodel = \"r\"\nprice = { input = -0.5 }\n",
                "rerankers.r.price.input",
            ),
            ("[models.g]\nmodel = \"g\"\nprice = { output = inf }\n", "models.g.price.output"),
            ("[models.g]\nmodel = \"g\"\nprice = { cached = -0.1 }\n", "models.g.price.cached"),
            ("[models.g]\nmodel = \"g\"\nprice = { cache_write = nan }\n", "models.g.price.cache_write"),
            ("[usage]\ncurrency = \"USD\"\n", "currency"),
            ("[usage]\nprice = 1\n", "price"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nprice = 1\n", "price"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nprice = { output = 1 }\n", "output"),
            ("[rerankers.r]\nbase_url = \"http://x\"\nmodel = \"r\"\nprice = { cached = 1 }\n", "cached"),
        ] {
            rejected(bad, &[needle]);
        }
    }

    #[test]
    fn embedding_endpoints_and_qdrant_are_strict_and_validated() {
        use crate::semantic::embedding::EmbeddingApi;
        let defaults = with_base("").expect("minimal");
        insta::assert_debug_snapshot!("configuration-embedding-defaults", &defaults.profiles().embeddings["e"]);
        insta::assert_debug_snapshot!("configuration-qdrant-defaults", defaults.qdrant());

        let full = load_from_sources(
            Some((
                Path::new("<test>"),
                "[embeddings.remote]\napi = \"openai\"\nbase_url = \"https://api.example/v1\"\nmodel = \"m\"\n\
                 api_key_env = \"EMB_KEY\"\ndimensions = 768\nbatch_size = 2048\nquery_prefix = \"query: \"\n\
                 document_prefix = \"passage: \"\n[qdrant]\nurl = \"https://q.example:6334\"\napi_key_env = \"QD_KEY\"\n",
            )),
            &[],
        )
        .expect("full config");
        let endpoint = &full.profiles().embeddings["remote"];
        assert_eq!(endpoint.api, EmbeddingApi::Openai);
        assert_eq!((endpoint.dimensions, endpoint.batch_size), (768, 2048));
        assert_eq!((endpoint.query_prefix.as_str(), endpoint.document_prefix.as_str()), ("query: ", "passage: "));
        assert_eq!(full.qdrant().rest_url.as_str(), "https://q.example:6333/", "the REST port on the gRPC host");
        let rest = with_base("[qdrant]\nrest_url = \"https://proxy.example/qdrant/\"\n").expect("rest_url");
        assert_eq!(rest.qdrant().rest_url.as_str(), "https://proxy.example/qdrant/");
        let missing_key = full.embedding_api_key("remote").expect_err("EMB_KEY is unset");
        assert!(missing_key.to_string().contains("embeddings.remote.api_key_env"), "{missing_key}");

        for (bad, needle) in [
            ("[embeddings.e2]\nbase_url = \"http://x\"\ndimensions = 4\n", "model"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 0\n", "embeddings.e2.dimensions"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nbatch_size = 2049\n", "embeddings.e2.batch_size"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nconcurrency = 0\n", "embeddings.e2.concurrency"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\napi = \"grpc\"\n", "openai"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nbase_url = \"ftp://x\"\n", "embeddings.e2.base_url"),
            ("[embeddings.E2]\nmodel = \"m\"\ndimensions = 4\n", "[embeddings.E2]"),
            ("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nembed_parts = []\n", "embed_parts"),
            ("[qdrant]\ncollection = \"zotero\"\n", "collection"),
            ("[qdrant]\nurl = \"nope\"\n", "url"),
            ("[qdrant]\nrest_url = \"ftp://q.example\"\n", "qdrant.rest_url"),
            ("[embedding]\nmodel = \"m\"\n", "embedding"),
            ("[search]\nmode = \"hybrid\"\n", "search"),
        ] {
            rejected(bad, &[needle]);
        }
    }

    #[test]
    fn vectors_are_compositions_validated_by_type_and_level() {
        use crate::semantic::profiles::{Composition, ContextPart, ElementPart, Level, VectorKind};
        let config = with_base(
            "[vectors.eq]\ntype = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\nblocks = [\"equation\", \"text\"]\n\
             context = [\"headings\", \"title\"]\n\
             [vectors.kw2]\ntype = \"bm25\"\nlevel = \"chunk\"\nlanguage = \"none\"\nstopwords = [\"zeta\", \"alpha\", \"zeta\"]\n",
        )
        .expect("valid");
        let profiles = config.profiles();
        assert_eq!(
            profiles.vectors["eq"].composition,
            Composition::Chunk {
                blocks: Some(vec!["equation".into(), "text".into()]),
                context: vec![ContextPart::Title, ContextPart::Headings],
            },
            "context lines are kept in composition order"
        );
        let VectorKind::Bm25(custom) = &profiles.vectors["kw2"].kind else {
            panic!("bm25");
        };
        assert_eq!((custom.language.as_str(), custom.stopwords.clone()), ("none", vec!["alpha".into(), "zeta".into()]));

        let vector = |body: &str| format!("[vectors.v]\n{body}\n");
        for (body, needles) in [
            ("type = \"dense\"\nlevel = \"chunk\"\nembedding = \"missing\"", &["vectors.v.embedding", "missing"][..]),
            ("type = \"dense\"\nlevel = \"chunk\"", &["vectors.v.embedding"]),
            (
                "type = \"dense\"\nlevel = \"document\"\nembedding = \"e\"\nblocks = [\"text\"]",
                &["vectors.v.blocks", "document"],
            ),
            (
                "type = \"dense\"\nlevel = \"document\"\nembedding = \"e\"\ncontext = [\"title\"]",
                &["vectors.v.context"],
            ),
            (
                "type = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\nfields = [\"title\"]",
                &["vectors.v.fields", "chunk"],
            ),
            (
                "type = \"dense\"\nlevel = \"document\"\nembedding = \"e\"\nfields = [\"bogus\"]",
                &["vectors.v.fields", "bogus"],
            ),
            ("type = \"dense\"\nlevel = \"document\"\nembedding = \"e\"\nfields = []", &["vectors.v.fields"]),
            ("type = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\nblocks = []", &["vectors.v.blocks"]),
            (
                "type = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\ncontext = [\"title\", \"title\"]",
                &["vectors.v.context"],
            ),
            ("type = \"dense\"\nlevel = \"chunk\"\nembedding = \"e\"\nlanguage = \"english\"", &["vectors.v.language"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\nembedding = \"e\"", &["vectors.v.embedding"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\nlanguage = \"English\"", &["vectors.v.language", "english"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\nlanguage = \"klingon\"", &["vectors.v.language"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\nstopwords = [\"Two words\"]", &["vectors.v.stopwords"]),
            ("type = \"sparse\"\nlevel = \"chunk\"", &["sparse"]),
            ("type = \"bm25\"\nlevel = \"section\"", &["section"]),
            ("type = \"bm25\"\nlevel = \"figure\"\nblocks = [\"image\"]", &["vectors.v.blocks", "figure"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\nparts = [\"content\"]", &["vectors.v.parts", "chunk"]),
            ("type = \"bm25\"\nlevel = \"table\"\nparts = []", &["vectors.v.parts"]),
            ("type = \"bm25\"\nlevel = \"equation\"\ncontext = [\"enrichment\"]", &["vectors.v.context", "enrichment"]),
            ("type = \"bm25\"\nlevel = \"chunk\"\ncontext = [\"preceding\"]", &["vectors.v.context", "preceding"]),
            (
                "type = \"dense\"\nlevel = \"equation\"\nembedding = \"e\"\nparts = [\"content\"]",
                &["vectors.v.parts", "description"],
            ),
        ] {
            rejected(&vector(body), needles);
        }
        let elements =
            with_base("[vectors.eqs]\ntype = \"bm25\"\nlevel = \"equation\"\ncontext = [\"headings\", \"title\"]\n")
                .expect("element vectors");
        assert_eq!(
            elements.profiles().vectors["eqs"].composition,
            Composition::Element {
                level: Level::Equation,
                parts: vec![ElementPart::Content, ElementPart::Description],
                context: vec![ContextPart::Title, ContextPart::Headings],
            },
            "every part unless configured"
        );
        let ordered = with_base(
            "[vectors.eqs]\ntype = \"dense\"\nlevel = \"equation\"\nembedding = \"e\"\n\
             parts = [\"description\", \"content\"]\ncontext = [\"preceding\", \"headings\"]\n\
             [vectors.latex]\ntype = \"bm25\"\nlevel = \"equation\"\nparts = [\"content\"]\n",
        )
        .expect("a described dense equation vector and a LaTeX keyword vector");
        assert_eq!(
            ordered.profiles().vectors["eqs"].composition,
            Composition::Element {
                level: Level::Equation,
                parts: vec![ElementPart::Description, ElementPart::Content],
                context: vec![ContextPart::Headings, ContextPart::Preceding],
            },
            "parts keep their order; context lines have a fixed one"
        );

        let images = "[embeddings.img]\nmodel = \"m\"\ndimensions = 4\nimage = true\n";
        let pictures =
            with_base(&format!("{images}[vectors.pic]\ntype = \"image\"\nlevel = \"figure\"\nembedding = \"img\"\n"))
                .expect("an image vector");
        assert_eq!(
            pictures.profiles().vectors["pic"].composition,
            Composition::Image {
                level: Level::Figure,
            }
        );
        for (body, needles) in [
            ("type = \"image\"\nlevel = \"figure\"\nembedding = \"e\"", &["embeddings.e", "image = true"][..]),
            ("type = \"image\"\nlevel = \"table\"\nembedding = \"img\"", &["vectors.v.level", "figure"]),
            ("type = \"image\"\nlevel = \"figure\"", &["vectors.v.embedding"]),
            (
                "type = \"image\"\nlevel = \"figure\"\nembedding = \"img\"\nparts = [\"description\"]",
                &["vectors.v.parts"],
            ),
        ] {
            rejected(&format!("{images}{}", vector(body)), needles);
        }
    }

    #[test]
    fn indexes_name_unique_collections_and_defined_vectors() {
        let config = with_base(
            "[chunking]\ntarget_chars = 1200\n\
             [indexes.small]\ncollection = \"c_small\"\nvectors = [\"body\"]\n\
             chunking = { target_chars = 1000, max_chars = 2000 }\n",
        )
        .expect("valid");
        let small = &config.profiles().indexes["small"];
        assert_eq!((small.chunking.target_chars, small.chunking.max_chars), (1000, 2000));
        assert_eq!(small.chunking.min_chars, 300, "other keys come from [chunking]");
        let main = &config.profiles().indexes["main"];
        assert_eq!((main.chunking.target_chars, main.chunking.max_chars), (1200, 3200));
        assert_eq!(config.indexes(&[]).expect("all").len(), 2);
        assert_eq!(config.indexes(&["small".to_owned()]).expect("one")[0].name, "small");
        let unknown = config.indexes(&["nope".to_owned()]).expect_err("unknown index");
        assert!(unknown.to_string().contains("nope") && unknown.to_string().contains("small"), "{unknown}");

        rejected(
            "[indexes.other]\ncollection = \"c_main\"\nvectors = [\"body\"]\n",
            &["indexes.main", "indexes.other"],
        );
        rejected(
            "[indexes.other]\ncollection = \"c2\"\nvectors = [\"missing\"]\n",
            &["indexes.other.vectors", "missing"],
        );
        rejected("[indexes.other]\ncollection = \"c2\"\nvectors = []\n", &["indexes.other.vectors"]);
        rejected(
            "[indexes.other]\ncollection = \"c2\"\nvectors = [\"body\"]\nchunking = { target_chars = 5000 }\n",
            &["indexes.other", "target_chars"],
        );
        rejected("[indexes.other]\ncollection = \"c2\"\nvectors = [\"body\"]\nchunking = { size = 5 }\n", &["size"]);

        let none = ok(None, &[]).indexes(&[]).expect_err("no index");
        assert!(none.to_string().contains("[indexes.NAME]"), "{none}");
        let unsearchable = ok(None, &[]).retrieval().expect_err("no profile");
        assert!(unsearchable.to_string().contains("[retrieval.NAME]"), "{unsearchable}");
    }

    #[test]
    fn retrieval_profiles_resolve_and_validate() {
        use crate::semantic::profiles::Level;
        use crate::semantic::qdrant::Fusion;
        let config = with_base(
            "[rerankers.bge]\nbase_url = \"http://localhost:8080/v1\"\nmodel = \"bge\"\n\
             [retrieval]\ndefault = \"hybrid\"\n\
             [retrieval.hybrid]\ndescription = \"General.\"\nindex = \"main\"\nfusion = \"rrf\"\nrrf_k = 10\n\
             prefetch = [{ vector = \"body\" }, { vector = \"keywords\", candidates = 80 }]\n\
             rerank = { reranker = \"bge\", candidates = 30 }\n\
             [retrieval.papers]\ndescription = \"Papers.\"\nindex = \"main\"\n\
             prefetch = [{ vector = \"paper\" }]\n\
             [retrieval.in-papers]\ndescription = \"Passages of the best papers.\"\nindex = \"main\"\n\
             documents = { vector = \"paper\" }\nprefetch = [{ vector = \"body\" }]\n",
        )
        .expect("valid");
        let retrieval = config.retrieval().expect("profiles");
        assert_eq!(retrieval.default, "hybrid");
        let hybrid = &retrieval.profiles["hybrid"];
        assert_eq!(
            hybrid.fusion,
            Some(Fusion::Rrf {
                k: Some(10),
                weights: Vec::new()
            })
        );
        assert_eq!(hybrid.prefetch[1].candidates, 80);
        assert!(hybrid.prefetch.iter().all(|branch| branch.level == Level::Chunk));
        let rerank = hybrid.rerank.as_ref().expect("rerank");
        assert_eq!(rerank.candidates, 30);
        let papers = &retrieval.profiles["papers"];
        assert!(papers.fusion.is_none());
        assert_eq!(papers.prefetch[0].level, Level::Document);
        assert!(retrieval.profiles["in-papers"].documents.is_some());
        assert!(config.reranker_api_key("bge").expect("no key").is_none());

        let profile = |body: &str| {
            format!("[retrieval]\ndefault = \"p\"\n[retrieval.p]\ndescription = \"d\"\nindex = \"main\"\n{body}\n")
        };
        for (body, needles) in [
            ("prefetch = [{ vector = \"nope\" }]", &["retrieval.p.prefetch", "nope"][..]),
            ("prefetch = []", &["retrieval.p.prefetch"]),
            ("prefetch = [{ vector = \"body\", candidates = 0 }]", &["candidates"]),
            ("prefetch = [{ vector = \"body\", candidates = 1001 }]", &["candidates"]),
            ("prefetch = [{ vector = \"body\" }, { vector = \"keywords\" }]", &["retrieval.p.fusion"]),
            ("prefetch = [{ vector = \"body\" }]\nfusion = \"rrf\"", &["retrieval.p.fusion"]),
            ("prefetch = [{ vector = \"body\" }, { vector = \"keywords\" }]\nfusion = \"dbsf\"\nrrf_k = 3", &["rrf_k"]),
            ("prefetch = [{ vector = \"body\" }, { vector = \"keywords\" }]\nfusion = \"rrf\"\nrrf_k = 0", &["rrf_k"]),
            ("prefetch = [{ vector = \"body\" }, { vector = \"keywords\" }]\nfusion = \"max\"", &["max"]),
            (
                "prefetch = [{ vector = \"body\" }]\nrerank = { reranker = \"missing\" }",
                &["retrieval.p.rerank.reranker", "missing"],
            ),
            (
                "prefetch = [{ vector = \"body\" }]\ndocuments = { vector = \"body\" }",
                &["retrieval.p.documents", "document-level"],
            ),
            ("prefetch = [{ vector = \"paper\" }]\ndocuments = { vector = \"paper\" }", &["retrieval.p.documents"]),
            ("prefetch = [{ vector = \"body\", level = \"document\" }]", &["level"]),
            ("prefetch = [{ vector = \"body\" }]\nmode = \"hybrid\"", &["mode"]),
        ] {
            rejected(&profile(body), needles);
        }
        rejected(
            "[retrieval]\ndefault = \"p\"\n[retrieval.p]\ndescription = \" \"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n",
            &["retrieval.p.description"],
        );
        rejected(
            "[retrieval]\ndefault = \"p\"\n[retrieval.p]\ndescription = \"d\"\nindex = \"other\"\nprefetch = [{ vector = \"body\" }]\n",
            &["retrieval.p.index", "other"],
        );
        rejected(
            "[retrieval.p]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n",
            &["retrieval.default"],
        );
        rejected(
            "[retrieval]\ndefault = \"q\"\n[retrieval.p]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n",
            &["retrieval.default", "\"q\""],
        );
        rejected("[retrieval]\ndefault = \"p\"\n", &["[retrieval.NAME]"]);
        rejected("[retrieval]\ndefault = \"p\"\ncandidates = 5\n", &["retrieval.candidates"]);
        rejected("[rerankers.r]\nmodel = \"m\"\n", &["base_url"]);
        rejected(
            "[rerankers.r]\nbase_url = \"http://x\"\nmodel = \"m\"\nconcurrency = 65\n",
            &["rerankers.r.concurrency"],
        );
        rejected("[rerankers.r]\nbase_url = \"http://x\"\nmodel = \"m\"\napi = \"jina\"\n", &["cohere"]);
    }

    #[test]
    fn rerank_thresholds_default_per_reranker_and_override_per_profile() {
        let config = with_base(
            "[rerankers.bge]\nbase_url = \"http://x\"\nmodel = \"bge\"\nmin_relevance = 0.3\n\
             [rerankers.raw]\nbase_url = \"http://x\"\nmodel = \"logits\"\n\
             [retrieval]\ndefault = \"base\"\n\
             [retrieval.base]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n\
             rerank = { reranker = \"bge\" }\n\
             [retrieval.strict]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n\
             rerank = { reranker = \"bge\", min_relevance = 0.5 }\n\
             [retrieval.logits]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n\
             rerank = { reranker = \"raw\", min_relevance = -2.5 }\n\
             [retrieval.unfiltered]\ndescription = \"d\"\nindex = \"main\"\nprefetch = [{ vector = \"body\" }]\n\
             rerank = { reranker = \"raw\" }\n",
        )
        .expect("valid");
        let threshold = |name: &str| {
            config.retrieval().expect("profiles").profiles[name].rerank.as_ref().expect("rerank").min_relevance
        };
        assert_eq!(threshold("base"), Some(0.3), "the reranker's default");
        assert_eq!(threshold("strict"), Some(0.5), "the profile's override");
        assert_eq!(threshold("logits"), Some(-2.5), "logits are not range-checked");
        assert_eq!(threshold("unfiltered"), None);

        let profile = |body: &str| {
            format!(
                "[rerankers.bge]\nbase_url = \"http://x\"\nmodel = \"bge\"\n\
                 [retrieval]\ndefault = \"p\"\n[retrieval.p]\ndescription = \"d\"\nindex = \"main\"\n{body}\n"
            )
        };
        rejected(
            &profile("prefetch = [{ vector = \"body\" }]\nmin_relevance = 0.4"),
            &["retrieval.p", "min_relevance"],
        );
        rejected(
            &profile("prefetch = [{ vector = \"body\" }]\nrerank = { reranker = \"bge\", min_relevance = nan }"),
            &["retrieval.p.rerank.min_relevance"],
        );
        rejected(
            "[rerankers.r]\nbase_url = \"http://x\"\nmodel = \"m\"\nmin_relevance = inf\n",
            &["rerankers.r.min_relevance"],
        );
        rejected("[embeddings.e2]\nmodel = \"m\"\ndimensions = 4\nmin_relevance = 0.4\n", &["min_relevance"]);
    }

    #[test]
    fn rrf_weights_need_rrf_and_one_positive_weight_per_prefetch() {
        use crate::semantic::qdrant::Fusion;
        let profile = |body: &str| {
            format!("[retrieval]\ndefault = \"p\"\n[retrieval.p]\ndescription = \"d\"\nindex = \"main\"\n{body}\n")
        };
        let two = "prefetch = [{ vector = \"body\" }, { vector = \"keywords\" }]";
        let config = with_base(&profile(&format!("{two}\nfusion = \"rrf\"\nrrf_k = 10\nrrf_weights = [3, 1.5]")))
            .expect("valid");
        assert_eq!(
            config.retrieval().expect("profiles").profiles["p"].fusion,
            Some(Fusion::Rrf {
                k: Some(10),
                weights: vec![3.0, 1.5]
            })
        );
        for body in [
            format!("{two}\nfusion = \"rrf\"\nrrf_weights = [1, 2, 3]"),
            format!("{two}\nfusion = \"rrf\"\nrrf_weights = [1]"),
            format!("{two}\nfusion = \"rrf\"\nrrf_weights = [1, 0]"),
            format!("{two}\nfusion = \"rrf\"\nrrf_weights = [1, -1]"),
            format!("{two}\nfusion = \"rrf\"\nrrf_weights = [1, inf]"),
            format!("{two}\nfusion = \"dbsf\"\nrrf_weights = [1, 2]"),
            "prefetch = [{ vector = \"body\" }]\nrrf_weights = [1]".to_owned(),
        ] {
            rejected(&profile(&body), &["retrieval.p.rrf_weights"]);
        }
    }

    #[test]
    fn chunking_namespace_has_defaults_and_validates_sizes() {
        use crate::semantic::mineru::chunker::{BibliographyPolicy, ChunkingConfig};
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = ok(None, &[]).chunking();
        let expected = ChunkingConfig::default();
        let mut sorted = expected.drop.clone();
        sorted.sort();
        assert_eq!(defaults.drop, sorted, "the drop list is canonical (sorted), so the fingerprint is stable");

        let configured = load(
            "[chunking]\ndrop = [\"page_footnote\", \"header\", \"header\"]\nbibliography = \"drop\"\n\
             target_chars = 1000\nmax_chars = 1000\nmin_chars = 10\n",
        )
        .expect("valid chunking")
        .chunking();
        assert_eq!(configured.drop, ["header", "page_footnote"]);
        assert_eq!(configured.bibliography, BibliographyPolicy::Drop);
        assert_eq!((configured.target_chars, configured.max_chars, configured.min_chars), (1000, 1000, 10));

        let inconsistent = load("[chunking]\ntarget_chars = 4000\nmax_chars = 3000\n").expect_err("target above max");
        let message = inconsistent.to_string();
        assert!(message.contains("target_chars") && message.contains("max_chars"), "message: {message}");
        for bad in [
            "[chunking]\nmin_chars = 0\n",
            "[chunking]\nmin_chars = 1600\n",
            "[chunking]\nbibliography = \"keep\"\n",
            "[chunking]\ndrop = [\"\"]\n",
            "[chunking]\ntarget = 5\n",
        ] {
            assert!(load(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn enrichment_targets_name_their_models() {
        use crate::semantic::enrich::Target;

        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        assert!(ok(None, &[]).enrichment().is_none(), "absent means disabled");
        let models = "[models.local]\nmodel = \"gemma4:e2b\"\n\
                      [models.hosted]\nbase_url = \"https://api.example/v1\"\nmodel = \"m\"\n\
                      api_key_env = \"E_KEY\"\nvision = true\nreasoning_effort = \"none\"\ntimeout_seconds = 5\n";
        assert!(load(models).expect("models alone").enrichment().is_none(), "models without targets enrich nothing");
        assert!(load(&format!("{models}[enrichment]\n")).expect("no tables").enrichment().is_none());

        let full = load(&format!(
            "{models}[enrichment.context]\nmodel = \"local\"\n\
             [enrichment.figures]\nmodel = \"hosted\"\nwindow_chars = 100\n"
        ))
        .expect("targets")
        .enrichment()
        .expect("enabled");
        assert_eq!(full.targets.keys().copied().collect::<Vec<_>>(), [Target::Context, Target::Figures]);
        let figures = &full.targets[&Target::Figures];
        assert_eq!((figures.model.name.as_str(), figures.window_chars), ("hosted", 100));
        assert_eq!(figures.model.reasoning_effort.as_deref(), Some("none"));
        assert_eq!(figures.model.timeout.as_secs(), 5);

        let undefined = load(&format!("{models}[enrichment.tables]\nmodel = \"missing\"\n")).expect_err("undefined");
        assert!(undefined.to_string().contains("enrichment.tables") && undefined.to_string().contains("missing"));
        let blind = load(&format!("{models}[enrichment.figures]\nmodel = \"local\"\n")).expect_err("no vision");
        assert!(blind.to_string().contains("enrichment.figures") && blind.to_string().contains("models.local"));
        for bad in [
            "[enrichment]\nmodel = \"m\"\n",
            "[enrichment]\ntargets = [\"context\"]\n",
            "[enrichment.elements]\nmodel = \"local\"\n",
            "[enrichment.context]\nmodel = \"local\"\nwindow_chars = 0\n",
            "[enrichment.context]\nmodel = \"local\"\ntimeout_seconds = 5\n",
            "[models.x]\nmodel = \"\"\n",
            "[models.x]\nmodel = \"m\"\ntimeout_seconds = 0\n",
            "[models.x]\nmodel = \"m\"\nconcurrency = 65\n",
            "[models.x]\nmodel = \"m\"\nbase_url = \"ftp://x\"\n",
            "[models.x]\nmodel = \"m\"\napi_key_env = \"\"\n",
            "[models.x]\nmodel = \"m\"\nreasoning_effort = \"\"\n",
            "[models.x]\nmodel = \"m\"\ntemperature = 1\n",
            "[models.X]\nmodel = \"m\"\n",
        ] {
            assert!(load(&format!("{models}{bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn translator_namespace_has_defaults_and_validates() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = ok(None, &[]).translator();
        assert_eq!(load("[translator]\n").expect("empty namespace").translator(), defaults);

        let full =
            load("[translator]\nbase_url = \"https://translate.example/\"\ntimeout_seconds = 5\nconcurrency = 64\n")
                .expect("full")
                .translator();
        assert_eq!(full.base_url.as_str(), "https://translate.example/");
        assert_eq!((full.timeout.as_secs(), full.concurrency), (5, 64));
        for bad in [
            "[translator]\nbase_url = \"ftp://x\"\n",
            "[translator]\nbase_url = \"not a url\"\n",
            "[translator]\ntimeout_seconds = 0\n",
            "[translator]\nconcurrency = 0\n",
            "[translator]\nconcurrency = 65\n",
            "[translator]\ntimeout_secs = 5\n",
        ] {
            assert!(load(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mcp_namespace_accepts_loopback_binds_and_valid_paths_only() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let http = load("[mcp]\ntransport = \"http\"\nbind = \"[::1]:0\"\npath = \"/api/mcp-v1\"\n")
            .expect("IPv6 loopback")
            .mcp();
        assert_eq!(http.transport, McpTransport::Http);
        assert_eq!(http.bind, "[::1]:0".parse::<SocketAddr>().expect("address"));
        assert_eq!(http.path, "/api/mcp-v1");
        for bad in [
            "[mcp]\nbind = \"0.0.0.0:23120\"\n",
            "[mcp]\nbind = \"[::]:23120\"\n",
            "[mcp]\nbind = \"192.168.1.20:23120\"\n",
            "[mcp]\nbind = \"localhost:23120\"\n",
            "[mcp]\npath = \"mcp\"\n",
            "[mcp]\npath = \"/mcp/\"\n",
            "[mcp]\npath = \"/{name}\"\n",
            "[mcp]\ntransport = \"sse\"\n",
            "[mcp]\ntoken = \"x\"\n",
            "[mcp]\nmax_response_chars = 10\n",
        ] {
            assert!(load(bad).is_err(), "{bad}");
        }
        let error = load("[mcp]\nbind = \"0.0.0.0:23120\"\n").err().map(|error| error.to_string());
        assert!(error.is_some_and(|message| message.contains("mcp.bind") && message.contains("authentication")));
        let error = load("[mcp]\nmax_response_chars = 10\n").err().map(|error| error.to_string());
        assert!(error.is_some_and(|message| message.contains("mcp.max_response_chars")));
        let smaller = load("[mcp]\nmax_response_chars = 8000\n").expect("8000").mcp();
        assert_eq!(smaller.max_response_chars, 8000);
    }

    #[test]
    fn mcp_flags_take_precedence_over_the_namespace() {
        let config =
            load_from_sources(Some((Path::new("<test>"), "[mcp]\ntransport = \"http\"\n")), &[]).expect("http").mcp();
        let address = |text: &str| text.parse::<SocketAddr>().expect("address");
        let overridden = config.clone().with_overrides(None, Some(address("127.0.0.2:9000"))).expect("loopback");
        assert_eq!((overridden.transport, overridden.bind), (McpTransport::Http, address("127.0.0.2:9000")));
        let stdio = config.clone().with_overrides(Some(McpTransport::Stdio), None).expect("stdio");
        assert_eq!(stdio.transport, McpTransport::Stdio);
        assert!(config.clone().with_overrides(None, Some(address("10.0.0.1:9000"))).is_err());
        assert!(config.with_overrides(Some(McpTransport::Stdio), Some(address("127.0.0.1:9000"))).is_err());
    }

    #[test]
    fn unset_secret_variable_is_named_but_no_value_is_printed() {
        let error =
            required_secret("embedding.api_key_env", Some("LABORO_TEST_SURELY_UNSET_VAR")).expect_err("unset variable");
        assert!(error.to_string().contains("LABORO_TEST_SURELY_UNSET_VAR"));
        assert!(required_secret("embedding.api_key_env", None).expect("no reference").is_none());
    }

    #[test]
    fn applies_toml_then_environment_precedence() {
        let resolved = ok(
            Some("[zotero]\nlibrary_type = \"groups\"\n"),
            &[("ZOTERO_LIBRARY_TYPE", "users"), ("ZOTERO_LIBRARY_ID", "42")],
        );
        assert_eq!(resolved.zotero().library_type, LibraryType::Users);
        assert_eq!(resolved.zotero().library_id, 42);
        // CLI --config selection is the only phase-1 CLI field; TOML wins
        // over defaults, environment over TOML.
        let only_toml = ok(Some("[zotero]\nlocal_base_url = \"http://127.0.0.1:9999/api/\"\n"), &[]);
        assert_eq!(only_toml.zotero().local_base_url.as_str(), "http://127.0.0.1:9999/api/");
    }

    #[test]
    fn configuration_defaults_match_reference_snapshot() {
        let resolved = ok(None, &[]);
        insta::assert_debug_snapshot!("configuration-zotero-defaults", resolved.zotero());
        insta::assert_debug_snapshot!("configuration-mineru-defaults", resolved.mineru());
    }

    #[test]
    fn cli_command_debug_asserts_hold() {
        use clap::CommandFactory;
        crate::delivery::cli::Cli::command().debug_assert();
    }

    #[test]
    fn storage_defaults_fall_back_to_local_data_directory() {
        // Without platform dirs the pure resolver must demand explicit paths
        // rather than guess; with explicit values it must honor them.
        let resolved = load_from_sources(Some((Path::new("<test>"), "[storage]\ncache_dir = \"/tmp/cache\"\n")), &[]);
        // BaseDirs is available on supported desktop targets; either way the
        // explicit values must win.
        if let Ok(resolved) = resolved {
            assert_eq!(resolved.storage().cache_dir, PathBuf::from("/tmp/cache"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_secret_value_is_not_echoed() {
        use std::os::unix::ffi::OsStringExt;

        let raw = std::ffi::OsString::from_vec(b"hunter2\xff".to_vec());
        let error = resolve_secret("zotero.api_key", "ZOTERO_TEST_KEY", |_| Err(std::env::VarError::NotUnicode(raw)))
            .expect_err("non-unicode value");
        assert!(matches!(error, ConfigError::InvalidCrossField { .. }));
        assert!(!error.to_string().contains("hunter2"));
    }
}

#[cfg(test)]
mod matrix_tests {
    use super::*;
    use crate::zotero::indexing_source::LibraryType;

    fn ok(toml: Option<&str>, env: &[(&str, &str)]) -> ResolvedConfig {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        load_from_sources(toml.map(|text| (std::path::Path::new("<test>"), text)), &env)
            .expect("configuration should load")
    }

    #[test]
    fn explicit_missing_file_is_a_source_read_error() {
        let err = load(ConfigSource::Explicit(std::path::PathBuf::from("/definitely-missing-laboro.toml")))
            .expect_err("missing explicit file");
        assert!(matches!(err, ConfigError::SourceRead { .. }));
    }

    #[test]
    fn env_overrides_apply_and_empty_values_are_treated_as_absent() {
        let resolved = ok(None, &[("ZOTERO_LIBRARY_TYPE", "groups"), ("ZOTERO_LIBRARY_ID", "99")]);
        assert_eq!(resolved.zotero().library_type, LibraryType::Groups);
        assert_eq!(resolved.zotero().library_id, 99);
        // empty override resolves as default, not as an empty string
        let resolved = ok(None, &[("ZOTERO_LOCAL_BASE_URL", "")]);
        assert_eq!(resolved.zotero().local_base_url.as_str(), "http://localhost:23119/api/");
    }

    #[test]
    fn toml_precedes_defaults_and_env_precedes_toml() {
        let toml_with_env = r#"
[zotero]
local_base_url = "http://127.0.0.1:23119/api/"
"#;
        let resolved = ok(Some(toml_with_env), &[("ZOTERO_LOCAL_BASE_URL", "http://env-extra:1/")]);
        assert_eq!(resolved.zotero().local_base_url.as_str(), "http://env-extra:1/");
        let resolved = ok(Some(toml_with_env), &[]);
        assert_eq!(resolved.zotero().local_base_url.as_str(), "http://127.0.0.1:23119/api/");
    }

    #[test]
    fn sample_resolves_to_the_built_in_defaults() {
        let sample = ok(Some(SAMPLE_TOML), &[]);
        let defaults = ok(None, &[]);
        assert_eq!(format!("{:?}", sample.zotero()), format!("{:?}", defaults.zotero()));
        assert_eq!(sample.storage(), defaults.storage());
        assert_eq!(format!("{:?}", sample.mineru()), format!("{:?}", defaults.mineru()));
        assert_eq!(format!("{:?}", sample.chunking()), format!("{:?}", defaults.chunking()));
        assert_eq!(format!("{:?}", sample.qdrant()), format!("{:?}", defaults.qdrant()));
        assert_eq!(sample.translator(), defaults.translator());
        assert_eq!(sample.mcp(), defaults.mcp());
        assert!(sample.enrichment().is_none());
        // Indexes and profiles have no default; the sample carries a working setup.
        assert!(sample.retrieval().is_ok());
        assert!(defaults.profiles().indexes.is_empty() && defaults.profiles().retrieval.is_none());
    }

    #[test]
    fn sample_names_every_namespace_and_key() {
        // Field names are read from the grammar source, so a new key fails this test until the
        // sample shows it (commented out when it has no default).
        let grammar = include_str!("grammar.rs");
        let mut current: Option<&str> = None;
        let mut missing = Vec::new();
        for line in grammar.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("pub(crate) struct ") {
                current = rest.split_whitespace().next().filter(|name| name.ends_with("Raw"));
            } else if line == "}" {
                current = None;
            } else if let (Some(owner), Some(rest)) = (current, line.strip_prefix("pub(crate) ")) {
                let Some((field, _)) = rest.split_once(':') else {
                    continue;
                };
                let field = field.trim_start_matches("r#");
                // Profile names are table keys, not a key of their own.
                if (owner, field) == ("RetrievalRaw", "profiles") {
                    continue;
                }
                let present = if owner == "EnrichmentRaw" {
                    // Targets are tables of their own.
                    SAMPLE_TOML
                        .lines()
                        .any(|l| l.trim_start_matches("# ").starts_with(&format!("[enrichment.{field}]")))
                } else if owner == "RootRaw" {
                    SAMPLE_TOML.lines().any(|l| {
                        let l = l.trim_start_matches("# ");
                        l.starts_with(&format!("[{field}]")) || l.starts_with(&format!("[{field}."))
                    })
                } else {
                    // A key line, or a key of an inline table.
                    SAMPLE_TOML.lines().any(|l| {
                        l.trim_start_matches("# ").starts_with(&format!("{field} = "))
                            || l.contains(&format!("{{ {field} = "))
                            || l.contains(&format!(", {field} = "))
                    })
                };
                if !present {
                    missing.push(format!("{owner}.{field}"));
                }
            }
        }
        assert!(missing.is_empty(), "config sample lacks: {missing:?}");
    }

    #[test]
    fn cache_dir_from_the_environment_beats_the_file() {
        let file = "[storage]\ncache_dir = \"/from/file\"\n";
        assert_eq!(ok(Some(file), &[]).storage().cache_dir, PathBuf::from("/from/file"));
        let env = [(CACHE_DIR_ENV, "/from/env")];
        assert_eq!(ok(Some(file), &env).storage().cache_dir, PathBuf::from("/from/env"));
        assert_eq!(ok(None, &env).storage().cache_dir, PathBuf::from("/from/env"));
        // Empty means unset.
        assert_eq!(ok(Some(file), &[(CACHE_DIR_ENV, "")]).storage().cache_dir, PathBuf::from("/from/file"));
    }

    #[test]
    fn config_dir_override_ignores_empty_and_resolves_relative_values() {
        assert_eq!(non_empty_dir(None), None);
        assert_eq!(non_empty_dir(Some("".into())), None);
        assert_eq!(non_empty_dir(Some("/t".into())), Some(PathBuf::from("/t")));
        let relative = non_empty_dir(Some("rel".into())).expect("set");
        assert!(relative.is_absolute() && relative.ends_with("rel"));
    }

    #[test]
    fn config_candidates_prefer_xdg_then_platform() {
        let home = Path::new("/home/u");
        let mac = Path::new("/home/u/Library/Application Support");
        assert_eq!(
            candidates_from(None, Some(home), Some(mac)),
            [PathBuf::from("/home/u/.config/laboro/config.toml"), mac.join("laboro/config.toml")]
        );
        assert_eq!(
            candidates_from(Some(PathBuf::from("/x")), Some(home), Some(mac))[0],
            PathBuf::from("/x/laboro/config.toml")
        );
        // A relative XDG_CONFIG_HOME is ignored; equal candidates (Linux) appear once.
        assert_eq!(
            candidates_from(Some(PathBuf::from("rel")), Some(home), Some(&home.join(".config"))),
            [PathBuf::from("/home/u/.config/laboro/config.toml")]
        );
    }
}
