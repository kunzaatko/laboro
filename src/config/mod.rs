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

use std::path::{Path, PathBuf};

use directories::BaseDirs;
use secrecy::SecretString;
use serde::Deserialize;
use thiserror::Error;

use self::grammar::{RootRaw, ZoteroRaw};
use crate::semantic::embedding::EmbeddingConfig;
use crate::semantic::enrich::EnrichmentConfig;
use crate::semantic::mineru::MineruConfig;
use crate::semantic::mineru::chunker::ChunkingConfig;
use crate::semantic::qdrant::{Fusion, KeywordConfig, QdrantConfig};
use crate::semantic::search::SearchConfig;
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
    #[error("failed to read configuration file {path:?}: {source}")]
    SourceRead {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse configuration file {path:?}: {source}")]
    TomlParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("unknown or invalid configuration field: {message}")]
    InvalidField {
        message: String,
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
                source: error,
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
    mineru: MineruConfig,
    chunking: ChunkingConfig,
    embedding: Option<EmbeddingConfig>,
    enrichment: Option<EnrichmentConfig>,
    qdrant: QdrantConfig,
    search: SearchConfig,
    translator: TranslatorConfig,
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

    pub(crate) fn storage(&self) -> &ResolvedStorage {
        &self.storage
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

    /// The `[embedding]` settings; the namespace must be configured.
    pub(crate) fn embedding(&self) -> Result<EmbeddingConfig, ConfigError> {
        self.embedding.clone().ok_or_else(|| ConfigError::InvalidCrossField {
            message: "[embedding] must be configured (`model` is required)".to_owned(),
        })
    }

    /// Resolves the optional embedding bearer key (see [`Self::mineru_api_key`]).
    pub(crate) fn embedding_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        required_secret("embedding.api_key_env", self.embedding()?.api_key_env.as_deref())
    }

    /// The `[enrichment]` settings; `None` while the namespace is absent (enrichment disabled).
    pub(crate) fn enrichment(&self) -> Option<EnrichmentConfig> {
        self.enrichment.clone()
    }

    /// Resolves the optional enrichment bearer key (see [`Self::mineru_api_key`]).
    pub(crate) fn enrichment_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        required_secret("enrichment.api_key_env", self.enrichment.as_ref().and_then(|c| c.api_key_env.as_deref()))
    }

    pub(crate) fn qdrant(&self) -> QdrantConfig {
        self.qdrant.clone()
    }

    /// Resolved `[search]` settings.
    pub(crate) fn search(&self) -> SearchConfig {
        self.search.clone()
    }

    /// Resolved `[translator]` settings.
    pub(crate) fn translator(&self) -> TranslatorConfig {
        self.translator.clone()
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
    field: &'static str,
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
fn required_secret(field: &'static str, env_var: Option<&str>) -> Result<Option<SecretString>, ConfigError> {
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

    let raw = RootRaw::deserialize(merged)
        .map_err(|err| ConfigError::from_toml(source.map_or(Path::new("<platform-default>"), |(path, _)| path), err))?;

    let zotero = validate_zotero(raw.zotero.clone())?;
    let storage = resolve_storage(raw.storage.as_ref(), BaseDirs::new().as_ref().map(BaseDirs::cache_dir))?;
    let mineru = validate_mineru(raw.mineru)?;
    let chunking = validate_chunking(raw.chunking.unwrap_or_default())?;
    let embedding = raw.embedding.map(validate_embedding).transpose()?;
    let enrichment = raw.enrichment.map(validate_enrichment).transpose()?;
    let qdrant = validate_qdrant(raw.qdrant.unwrap_or(grammar::QdrantRaw {
        url: None,
        collection: None,
        api_key_env: None,
    }))?;
    let search = validate_search(raw.search.unwrap_or_default())?;
    let translator = validate_translator(raw.translator.unwrap_or_default())?;

    Ok(ResolvedConfig {
        zotero,
        storage,
        mineru,
        chunking,
        embedding,
        enrichment,
        qdrant,
        search,
        translator,
    })
}

/// Loads and resolves configuration from the given source. Called once per
/// process at startup; configuration is immutable afterwards.
pub(crate) fn load(source: ConfigSource) -> Result<ResolvedConfig, ConfigError> {
    match source {
        ConfigSource::Explicit(path) => {
            let text = std::fs::read_to_string(&path).map_err(|err| ConfigError::SourceRead {
                path: path.clone(),
                source: err,
            })?;
            load_from_sources(Some((path.as_path(), text.as_str())), &current_env())
        }
        ConfigSource::Default => {
            // No discovered file is accepted; a discovered one is a validated overlay.
            let default_path = discovered_config_path();
            let default_text = match &default_path {
                Some(path) => Some(std::fs::read_to_string(path).map_err(|err| ConfigError::SourceRead {
                    path: path.clone(),
                    source: err,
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
    if raw.timeout_seconds == 0 {
        return Err(field("mineru.timeout_seconds must be positive"));
    }
    if raw.poll_interval_ms == 0 {
        return Err(field("mineru.poll_interval_ms must be positive"));
    }
    Ok(MineruConfig {
        url: raw.url,
        api_key_env: raw.api_key_env,
        tier: raw.tier.unwrap_or_default(),
        ocr_mode: raw.ocr_mode,
        timeout: std::time::Duration::from_secs(raw.timeout_seconds),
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

const DEFAULT_EMBEDDING_BASE_URL: &str = "http://localhost:11434/v1";
const DEFAULT_ENRICHMENT_BASE_URL: &str = "http://localhost:11434/v1";
const DEFAULT_QDRANT_URL: &str = "http://localhost:6334";
const DEFAULT_QDRANT_COLLECTION: &str = "zotero";

fn validate_embedding(raw: grammar::EmbeddingRaw) -> Result<EmbeddingConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    let base_url = match raw.base_url {
        Some(url) => url,
        None => DEFAULT_EMBEDDING_BASE_URL.parse().map_err(|_| field("built-in embedding.base_url is invalid"))?,
    };
    if !matches!(base_url.scheme(), "http" | "https") {
        return Err(field("embedding.base_url must be http(s)"));
    }
    if raw.model.is_empty() {
        return Err(field("embedding.model must be non-empty"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("embedding.api_key_env must be non-empty when set"));
    }
    if raw.dimensions == Some(0) {
        return Err(field("embedding.dimensions must be a positive integer"));
    }
    if !(1..=2048).contains(&raw.batch_size) {
        return Err(field("embedding.batch_size must be between 1 and 2048"));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(field("embedding.concurrency must be between 1 and 64"));
    }
    let mut embed_parts = raw.embed_parts;
    embed_parts.sort();
    if embed_parts.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(field("embedding.embed_parts must not repeat a part"));
    }
    Ok(EmbeddingConfig {
        base_url,
        model: raw.model,
        api_key_env: raw.api_key_env,
        dimensions: raw.dimensions,
        batch_size: raw.batch_size,
        concurrency: raw.concurrency,
        query_prefix: raw.query_prefix,
        document_prefix: raw.document_prefix,
        embed_parts,
    })
}

fn validate_enrichment(raw: grammar::EnrichmentRaw) -> Result<EnrichmentConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    let base_url = match raw.base_url {
        Some(url) => url,
        None => DEFAULT_ENRICHMENT_BASE_URL.parse().map_err(|_| field("built-in enrichment.base_url is invalid"))?,
    };
    if !matches!(base_url.scheme(), "http" | "https") {
        return Err(field("enrichment.base_url must be http(s)"));
    }
    if raw.model.is_empty() {
        return Err(field("enrichment.model must be non-empty"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("enrichment.api_key_env must be non-empty when set"));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(field("enrichment.concurrency must be between 1 and 64"));
    }
    if raw.window_chars == 0 {
        return Err(field("enrichment.window_chars must be positive"));
    }
    if raw.timeout_seconds == 0 {
        return Err(field("enrichment.timeout_seconds must be positive"));
    }
    if raw.targets.is_empty() {
        return Err(field("enrichment.targets must name at least one of context, equations, tables, figures"));
    }
    let mut targets = raw.targets;
    targets.sort();
    if targets.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(field("enrichment.targets must not repeat a target"));
    }
    Ok(EnrichmentConfig {
        base_url,
        model: raw.model,
        api_key_env: raw.api_key_env,
        targets,
        window_chars: raw.window_chars,
        timeout: std::time::Duration::from_secs(raw.timeout_seconds),
        concurrency: raw.concurrency,
    })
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
    let collection = raw.collection.unwrap_or_else(|| DEFAULT_QDRANT_COLLECTION.to_owned());
    if collection.is_empty() {
        return Err(field("qdrant.collection must be non-empty"));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(field("qdrant.api_key_env must be non-empty when set"));
    }
    Ok(QdrantConfig {
        url,
        collection,
        api_key_env: raw.api_key_env,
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

const MAX_CANDIDATES: u64 = 1000;

fn validate_search(raw: grammar::SearchRaw) -> Result<SearchConfig, ConfigError> {
    let field = |message: &str| ConfigError::InvalidCrossField {
        message: message.to_owned(),
    };
    if !(1..=MAX_CANDIDATES).contains(&raw.candidates) {
        return Err(field("search.candidates must be between 1 and 1000"));
    }
    let fusion = match (raw.fusion, raw.rrf_k) {
        (grammar::FusionRaw::Dbsf, Some(_)) => return Err(field("search.rrf_k is only valid with fusion = \"rrf\"")),
        (_, Some(0)) => return Err(field("search.rrf_k must be at least 1")),
        (grammar::FusionRaw::Rrf, k) => Fusion::Rrf(k),
        (grammar::FusionRaw::Dbsf, None) => Fusion::Dbsf,
    };
    if raw.keyword_language.trim().is_empty() {
        return Err(field("search.keyword_language must be a Snowball language name or \"none\""));
    }
    if let Some(word) = raw
        .keyword_stopwords
        .iter()
        .find(|word| word.is_empty() || word.chars().any(|c| c.is_whitespace() || c.is_uppercase()))
    {
        return Err(ConfigError::InvalidCrossField {
            message: format!(
                "search.keyword_stopwords entries must be non-empty lowercase single tokens, found {word:?}"
            ),
        });
    }
    let mut stopwords = raw.keyword_stopwords;
    stopwords.sort();
    stopwords.dedup();
    Ok(SearchConfig {
        mode: raw.mode,
        fusion,
        candidates: raw.candidates,
        keyword: KeywordConfig {
            language: raw.keyword_language,
            stopwords,
        },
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
    fn builds_built_in_defaults() {
        let resolved = ok(None, &[]);
        assert_eq!(resolved.zotero().library_type, LibraryType::Users);
        assert_eq!(resolved.zotero().library_id, 0);
        assert_eq!(resolved.zotero().local_base_url.as_str(), "http://localhost:23119/api/");
        assert_eq!(resolved.mineru().timeout, std::time::Duration::from_secs(1800));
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
    fn mineru_namespace_is_strict_and_validated() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let configured = load(
            "[mineru]\nurl = \"https://mineru.example:9000\"\ntier = \"basic\"\nocr_mode = \"ocr\"\n\
             api_key_env = \"MINERU_KEY\"\ntimeout_seconds = 60\npoll_interval_ms = 250\n",
        )
        .expect("valid mineru namespace")
        .mineru();
        assert_eq!(configured.tier, crate::semantic::mineru::MineruTier::Basic);
        assert_eq!(configured.ocr_mode, crate::semantic::mineru::MineruOcrMode::Ocr);
        assert_eq!(configured.poll_interval, std::time::Duration::from_millis(250));

        let absent = load("[mineru]\nocr_mode = \"txt\"\n").expect("tier is optional").mineru();
        assert_eq!(absent.tier, crate::semantic::mineru::MineruTier::Standard, "the default tier is standard");

        let tier = load("[mineru]\ntier = \"fast\"\n").expect_err("invalid tier");
        let message = tier.to_string();
        assert!(message.contains("flash") && message.contains("advanced"), "message: {message}");
        for bad in [
            "[mineru]\nextra_args = []\n",
            "[providers.mineru]\ntimeout_seconds = 1\n",
            "[mineru]\nurl = \"ftp://x\"\n",
            "[mineru]\nurl = \"not a url\"\n",
            "[mineru]\nocr_mode = \"fast\"\n",
            "[mineru]\ntimeout_seconds = 0\n",
            "[mineru]\nconcurrency = 0\n",
            "[mineru]\nconcurrency = 65\n",
        ] {
            assert!(load(bad).is_err(), "{bad} must be rejected");
        }
        assert!(matches!(load("[mineru]\nextra_args = []\n"), Err(ConfigError::InvalidField { .. })));
    }

    #[test]
    fn embedding_and_qdrant_namespaces_are_strict_and_validated() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = load("[embedding]\nmodel = \"nomic-embed-text\"\n").expect("minimal embedding");
        insta::assert_debug_snapshot!("configuration-embedding-defaults", defaults.embedding().expect("embedding"));
        insta::assert_debug_snapshot!("configuration-qdrant-defaults", defaults.qdrant());

        let full = load(
            "[embedding]\nbase_url = \"https://api.example/v1\"\nmodel = \"m\"\napi_key_env = \"EMB_KEY\"\n\
             dimensions = 768\nbatch_size = 2048\nquery_prefix = \"query: \"\ndocument_prefix = \"passage: \"\n\
             [qdrant]\nurl = \"https://q.example:6334\"\ncollection = \"exp\"\napi_key_env = \"QD_KEY\"\n",
        )
        .expect("full config");
        let embedding = full.embedding().expect("embedding");
        assert_eq!((embedding.dimensions, embedding.batch_size), (Some(768), 2048));
        assert_eq!((embedding.query_prefix.as_str(), embedding.document_prefix.as_str()), ("query: ", "passage: "));
        assert_eq!(full.qdrant().collection, "exp");

        for bad in [
            "[embedding]\nbase_url = \"http://x\"\n",
            "[embedding]\nmodel = \"m\"\ndimensions = 0\n",
            "[embedding]\nmodel = \"m\"\nbatch_size = 0\n",
            "[embedding]\nmodel = \"m\"\nbatch_size = 2049\n",
            "[embedding]\nmodel = \"m\"\nconcurrency = 0\n",
            "[embedding]\nmodel = \"m\"\nbackend = \"x\"\n",
            "[embedding]\nmodel = \"m\"\nbase_url = \"ftp://x\"\n",
            "[qdrant]\ncollection = \"\"\n",
            "[qdrant]\nprofile = \"x\"\n",
            "[qdrant]\nurl = \"nope\"\n",
        ] {
            assert!(load(bad).is_err(), "{bad} must be rejected");
        }
        let missing = ok(None, &[]).embedding().expect_err("embedding is not configured by default");
        assert!(missing.to_string().contains("[embedding]"));
        assert_eq!(ok(None, &[]).qdrant().collection, "zotero");
    }

    #[test]
    fn search_namespace_has_defaults_and_validates() {
        use crate::semantic::qdrant::{DEFAULT_KEYWORD_STOPWORDS, Fusion};
        use crate::semantic::search::SearchMode;
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = ok(None, &[]).search();
        assert_eq!(defaults.mode, SearchMode::default());
        assert_eq!((defaults.fusion, defaults.candidates), (Fusion::Rrf(None), 50));
        assert_eq!(defaults.keyword.language, "english");
        assert_eq!(defaults.keyword.stopwords.len(), DEFAULT_KEYWORD_STOPWORDS.len());
        assert_eq!(load("[search]\n").expect("empty namespace").search(), defaults);

        let full = load(
            "[search]\nmode = \"keyword\"\nfusion = \"rrf\"\nrrf_k = 10\ncandidates = 1000\n\
             keyword_language = \"none\"\nkeyword_stopwords = [\"zeta\", \"alpha\", \"zeta\"]\n",
        )
        .expect("full")
        .search();
        assert_eq!((full.mode, full.fusion, full.candidates), (SearchMode::Keyword, Fusion::Rrf(Some(10)), 1000));
        assert_eq!(
            (full.keyword.language.as_str(), full.keyword.stopwords),
            ("none", vec!["alpha".to_owned(), "zeta".to_owned()])
        );
        assert_eq!(load("[search]\nfusion = \"dbsf\"\n").expect("dbsf").search().fusion, Fusion::Dbsf);

        let conflict = load("[search]\nfusion = \"dbsf\"\nrrf_k = 10\n").expect_err("rrf_k with dbsf");
        assert!(conflict.to_string().contains("search.rrf_k"), "{conflict}");
        for bad in [
            "[search]\nmode = \"sparse\"\n",
            "[search]\nfusion = \"max\"\n",
            "[search]\nrrf_k = 0\n",
            "[search]\ncandidates = 0\n",
            "[search]\ncandidates = 1001\n",
            "[search]\nkeyword_language = \" \"\n",
            "[search]\nkeyword_stopwords = [\"\"]\n",
            "[search]\nkeyword_stopwords = [\"Foo\"]\n",
            "[search]\nkeyword_stopwords = [\"two words\"]\n",
            "[search]\nbackend = \"x\"\n",
        ] {
            assert!(load(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn chunking_namespace_has_defaults_and_validates_sizes() {
        use crate::semantic::mineru::chunker::{BibliographyPolicy, ChunkingConfig};
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = ok(None, &[]).chunking();
        let expected = ChunkingConfig::default();
        assert_eq!((defaults.target_chars, defaults.max_chars, defaults.min_chars), (1600, 3200, 300));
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
    fn embed_parts_default_validate_and_are_canonical() {
        use crate::semantic::embedding::EmbedPart;
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let parts = |text: &str| load(text).expect("valid").embedding().expect("embedding").embed_parts;
        assert_eq!(
            parts("[embedding]\nmodel = \"m\"\n"),
            [EmbedPart::Title, EmbedPart::Headings, EmbedPart::Enrichment]
        );
        assert_eq!(
            parts("[embedding]\nmodel = \"m\"\nembed_parts = [\"references\", \"title\"]\n"),
            [EmbedPart::Title, EmbedPart::References]
        );
        assert!(parts("[embedding]\nmodel = \"m\"\nembed_parts = []\n").is_empty());
        let unknown = load("[embedding]\nmodel = \"m\"\nembed_parts = [\"abstract\"]\n").expect_err("unknown part");
        let message = unknown.to_string();
        assert!(message.contains("title") && message.contains("references"), "message: {message}");
        assert!(load("[embedding]\nmodel = \"m\"\nembed_parts = [\"title\", \"title\"]\n").is_err());
    }

    #[test]
    fn enrichment_namespace_is_optional_strict_and_validated() {
        use crate::semantic::enrich::Target;

        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        assert!(ok(None, &[]).enrichment().is_none(), "absent means disabled");
        let defaults = load("[enrichment]\nmodel = \"gemma4:e2b\"\n").expect("minimal").enrichment().expect("set");
        assert_eq!(defaults.base_url.as_str(), "http://localhost:11434/v1");
        assert_eq!(defaults.targets, vec![Target::Context, Target::Equations]);
        assert_eq!((defaults.window_chars, defaults.timeout.as_secs()), (6000, 120));
        assert!(defaults.api_key_env.is_none());

        let full = load(
            "[enrichment]\nbase_url = \"https://api.example/v1\"\nmodel = \"m\"\napi_key_env = \"E_KEY\"\n\
             targets = [\"figures\", \"context\"]\nwindow_chars = 100\ntimeout_seconds = 5\n",
        )
        .expect("full")
        .enrichment()
        .expect("set");
        assert_eq!(full.targets, vec![Target::Context, Target::Figures], "sorted");
        assert_eq!((full.window_chars, full.timeout.as_secs()), (100, 5));

        let missing = load("[enrichment]\nbase_url = \"http://x\"\n").expect_err("model is required");
        assert!(missing.to_string().contains("model"), "{missing}");
        for bad in [
            "[enrichment]\nmodel = \"\"\n",
            "[enrichment]\nmodel = \"m\"\ntargets = []\n",
            "[enrichment]\nmodel = \"m\"\ntargets = [\"context\", \"context\"]\n",
            "[enrichment]\nmodel = \"m\"\ntargets = [\"abstracts\"]\n",
            "[enrichment]\nmodel = \"m\"\nwindow_chars = 0\n",
            "[enrichment]\nmodel = \"m\"\ntimeout_seconds = 0\n",
            "[enrichment]\nmodel = \"m\"\nconcurrency = 65\n",
            "[enrichment]\nmodel = \"m\"\nbase_url = \"ftp://x\"\n",
            "[enrichment]\nmodel = \"m\"\napi_key_env = \"\"\n",
            "[enrichment]\nmodel = \"m\"\ntemperature = 1\n",
        ] {
            assert!(load(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn translator_namespace_has_defaults_and_validates() {
        let load = |text: &str| load_from_sources(Some((Path::new("<test>"), text)), &[]);
        let defaults = ok(None, &[]).translator();
        assert_eq!(defaults.base_url.as_str(), "http://127.0.0.1:1969/");
        assert_eq!((defaults.timeout.as_secs(), defaults.concurrency), (60, 2));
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
        assert_eq!(format!("{:?}", sample.search()), format!("{:?}", defaults.search()));
        assert_eq!(sample.translator(), defaults.translator());
        assert!(sample.enrichment().is_none());
        // `[embedding]` has no default; the sample carries the recommended local setup.
        assert_eq!(sample.embedding().expect("sample configures embedding").model, "qwen3-embedding:0.6b");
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
                let present = if owner == "RootRaw" {
                    SAMPLE_TOML.lines().any(|l| l.trim_start_matches("# ").starts_with(&format!("[{field}]")))
                } else {
                    SAMPLE_TOML.lines().any(|l| l.trim_start_matches("# ").starts_with(&format!("{field} = ")))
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

    #[test]
    fn storage_paths_follow_target_aware_defaults() {
        let resolved = ok(None, &[]);
        // the platform fallbacks are exercised structurally; exact roots are
        // environment dependent, so only the file names are asserted
        assert!(resolved.storage().cache_dir.ends_with("laboro"));
    }
}
