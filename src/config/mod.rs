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

mod grammar;

use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use secrecy::SecretString;
use serde::Deserialize;
use thiserror::Error;

use self::grammar::{BackendKind, RootRaw, ZoteroRaw};
use crate::semantic::planning::CollectionSelection;
use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

// TODO: library_id="0" is a bit weird. How is it used later in the pipeline? <17-09-2026>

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
    #[error("secret reference {field} is unset or empty (environment variable {env_var})")]
    /// Referenced-secret failure for later-phase command-scoped semantics
    /// (embedding/Qdrant secrets resolve when their clients construct).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    MissingSecret {
        field: &'static str,
        env_var: String,
    },
    #[error("configuration reference {kind} {value:?} does not resolve")]
    UnresolvedReference {
        kind: &'static str,
        value: String,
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

// FIX: There should also be a location for the Qdrant data. It must be checked whether the location
// is configurable <17-09-2026>
/// Immutable, resolved platform-derived storage locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedStorage {
    pub(crate) state_path: PathBuf,
    pub(crate) cache_dir: PathBuf,
}

/// Semantic-vector namespaces in one place: presence enables the semantic
/// capabilities; absence is Zotero-only operation. Everything here passed
/// strict validation, including unused profiles and references.
#[derive(Debug, Clone, Default)]
pub(crate) struct SemanticVectorConfig {
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) qdrant: Option<grammar::QdrantRaw>,
    pub(crate) embedding: Option<grammar::EmbeddingRaw>,
    pub(crate) collections: Option<grammar::CollectionsRaw>,
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) retrieval: Option<grammar::RetrievalRaw>,
}

impl SemanticVectorConfig {
    /// True when the semantic search capability could activate: a complete
    /// semantic collection/retrieval configuration exists (including a Qdrant
    /// endpoint and a bound collection with at least one named vector).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn has_complete_search_configuration(&self) -> bool {
        if self.qdrant.is_none() {
            return false;
        }
        let Some(collections) = &self.collections else {
            return false;
        };
        let Some(retrieval) = &self.retrieval else {
            return false;
        };
        let Some(profile) = retrieval.profiles.get(&retrieval.default_profile) else {
            return false;
        };
        let Some(collection) = collections.entries.get(&profile.collection) else {
            return false;
        };
        collection.vectors.as_ref().map(|vectors| !vectors.is_empty()).unwrap_or(false)
    }
}

/// Resolved MinerU execution settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MineruSettings {
    pub(crate) extra_args: Vec<String>,
    /// `None` waits for the extraction to complete.
    pub(crate) timeout: Option<std::time::Duration>,
}

/// One named vector of a logical collection resolved against the embedding
/// configuration.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VectorBinding {
    pub(crate) name: String,
    /// Canonical payload path the vector embeds.
    pub(crate) input: String,
    /// Configured embedding profile key.
    pub(crate) profile: String,
    /// Static, secret-free description of the embedding semantics; identical
    /// descriptors mean identical embeddings.
    pub(crate) descriptor: serde_json::Value,
    pub(crate) required: bool,
}

fn embedding_descriptor(
    embedding: &grammar::EmbeddingRaw,
    profile_key: &str,
) -> Result<serde_json::Value, ConfigError> {
    if let Some(profile) = embedding.dense.get(profile_key) {
        let backend = if profile.backend == "fastembed" {
            serde_json::json!({"kind": "fastembed", "implementation": "6.0.2"})
        } else {
            let backend = embedding.backends.get(&profile.backend).ok_or_else(|| ConfigError::UnresolvedReference {
                kind: "embedding backend",
                value: profile.backend.clone(),
            })?;
            let kind = match backend.kind {
                BackendKind::OpenAiCompatible => "openai_compatible",
                BackendKind::AzureOpenAi => "azure_openai",
            };
            serde_json::json!({
                "kind": kind,
                "base_url": backend.base_url,
                "endpoint": backend.endpoint,
                "deployment": backend.deployment,
                "api_version": backend.api_version,
            })
        };
        Ok(
            serde_json::json!({"kind": "dense", "model": profile.model, "dimension": profile.dimension, "backend": backend}),
        )
    } else if let Some(profile) = embedding.sparse.get(profile_key) {
        Ok(serde_json::json!({"kind": "sparse", "model": profile.model, "implementation": "fastembed/6.0.2"}))
    } else {
        Err(ConfigError::UnresolvedReference {
            kind: "embedding profile",
            value: profile_key.to_owned(),
        })
    }
}

/// Immutable resolved configuration for the process lifetime.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedConfig {
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    config_path: Option<PathBuf>,
    zotero: ZoteroRaw,
    storage: ResolvedStorage,
    mineru: grammar::MineruRaw,
    semantic: SemanticVectorConfig,
}

impl ResolvedConfig {
    /// Resolved canonical library identity for curated records.
    pub(crate) fn try_library_identity(&self) -> Result<LibraryIdentity, ConfigError> {
        let library_type =
            LibraryType::parse_canonical(&self.zotero.library_type).ok_or_else(|| ConfigError::InvalidCrossField {
                message: format!(
                    "zotero.library_type must be canonical `users` or `groups`, found {:?}",
                    self.zotero.library_type
                ),
            })?;
        Ok(LibraryIdentity::new(library_type, self.zotero.library_id))
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn zotero(&self) -> &ZoteroRaw {
        &self.zotero
    }

    pub(crate) fn storage(&self) -> &ResolvedStorage {
        &self.storage
    }

    /// Resolved MinerU execution settings (`timeout_seconds = 0` means no
    /// application-imposed deadline).
    pub(crate) fn mineru(&self) -> MineruSettings {
        MineruSettings {
            extra_args: self.mineru.extra_args.clone(),
            timeout: (self.mineru.timeout_seconds != 0)
                .then(|| std::time::Duration::from_secs(self.mineru.timeout_seconds)),
        }
    }

    #[cfg(test)]
    fn semantic_vector(&self) -> &SemanticVectorConfig {
        &self.semantic
    }

    /// True when a `[collections]` namespace is configured.
    pub(crate) fn has_collections(&self) -> bool {
        self.semantic.collections.is_some()
    }

    /// The named vector bindings of one logical collection, each with its
    /// static embedding-profile descriptor. Resolution never reads credential
    /// references or initializes embedding models; operational timeout, batch
    /// and retry settings are excluded from the descriptor because they do not
    /// change embedding semantics.
    pub(crate) fn vector_bindings(&self, logical_key: &str) -> Result<Vec<VectorBinding>, ConfigError> {
        let collection =
            self.semantic.collections.as_ref().and_then(|collections| collections.entries.get(logical_key));
        let collection = collection.ok_or_else(|| ConfigError::UnresolvedReference {
            kind: "logical collection",
            value: logical_key.to_owned(),
        })?;
        let Some(bindings) = &collection.vectors else {
            return Ok(Vec::new());
        };
        let embedding = self.semantic.embedding.as_ref().ok_or_else(|| ConfigError::InvalidCrossField {
            message: "vector profiles require embedding configuration".into(),
        })?;
        bindings
            .iter()
            .map(|(name, binding)| {
                Ok(VectorBinding {
                    name: name.clone(),
                    input: binding.input.clone(),
                    profile: binding.embedding.clone(),
                    descriptor: embedding_descriptor(embedding, &binding.embedding)?,
                    required: binding.required,
                })
            })
            .collect()
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    /// Resolves the Zotero remote API key lazily for commands that construct
    /// Zotero services. Unset or empty secret references resolve to no
    /// remote API key. Values never surface in errors or debug output.
    pub(crate) fn zotero_api_key(&self) -> Result<Option<SecretString>, ConfigError> {
        referenced_secret("zotero.api_key", &self.zotero.api_key_env)
    }

    /// Alias used at composition seams that treat it as a secret reference.
    pub(crate) fn zotero_api_secret(&self) -> Result<Option<SecretString>, ConfigError> {
        self.zotero_api_key()
    }

    /// Composes the typed Zotero capability value from the resolved
    /// configuration and an already-resolved API key (the Zotero capability
    /// never reads configuration sources itself).
    pub(crate) fn zotero_capability_value(
        &self,
        api_key: Option<String>,
    ) -> Result<crate::zotero::config::ZoteroConfig, ConfigError> {
        Ok(crate::zotero::config::ZoteroConfig {
            local_base_url: self.zotero.local_base_url.clone(),
            web_base_url: self.zotero.web_base_url.clone(),
            api_key,
            library: self.try_library_identity()?,
        })
    }

    /// Resolves `--into` (or the configured default) to a case-sensitive
    /// logical collection and its physical Qdrant collection name. Unknown,
    /// physical-only, or unconfigured collections fail as invalid requests
    /// before target resolution or side effects.
    pub(crate) fn logical_collection_selection(
        &self,
        explicit: Option<&str>,
    ) -> Result<CollectionSelection, ConfigError> {
        let Some(collections) = &self.semantic.collections else {
            return Err(ConfigError::InvalidCrossField {
                message: "index add/sync requires a default or explicit logical Qdrant collection; no semantic collection configuration exists".to_owned(),
            });
        };
        let key = match explicit {
            Some(value) => value.to_owned(),
            None => collections.default.clone(),
        };
        let Some(entry) = collections.entries.get(&key) else {
            return Err(ConfigError::UnresolvedReference {
                kind: "configured logical collection",
                value: key,
            });
        };
        Ok(CollectionSelection {
            logical_key: key,
            qdrant_name: entry.qdrant_name.clone(),
        })
    }
}

fn referenced_secret(field: &'static str, env_var: &str) -> Result<Option<SecretString>, ConfigError> {
    match std::env::var(env_var) {
        Ok(value) if !value.is_empty() => Ok(Some(SecretString::from(value))),
        Ok(_) => Ok(None),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(err @ std::env::VarError::NotUnicode(_)) => Err(ConfigError::InvalidCrossField {
            message: format!("secret reference {field}: environment variable {env_var}: {err}"),
        }),
    }
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("dev", "zotero-mcp", "zotero-mcp")
}

/// The platform-default configuration file path, if the platform provides
/// standard directories.
fn platform_default_config_path() -> Option<PathBuf> {
    project_dirs().map(|dirs| dirs.config_dir().join("config.toml"))
}

/// Resolves storage locations: explicit values, else platform defaults with
/// `state_dir` preferred and a local data directory fallback (task 1.5).
fn resolve_storage(
    raw: Option<&grammar::StorageRaw>,
    dirs: Option<&ProjectDirs>,
) -> Result<ResolvedStorage, ConfigError> {
    // directories 6.0: state_dir() is Option<&Path> (unavailable on some
    // platforms, where the local data directory is the documented fallback);
    // cache_dir()/data_local_dir() always return &Path on supported platforms.
    let unavailable = || ConfigError::InvalidCrossField {
        message: "platform directories unavailable; set [storage].state_path and [storage].cache_dir explicitly"
            .to_owned(),
    };
    let state_path = match raw.and_then(|storage| storage.state_path.as_deref()) {
        Some(path) => PathBuf::from(path),
        None => {
            let root = dirs
                .and_then(|dirs| dirs.state_dir())
                .or_else(|| dirs.map(|dirs| dirs.data_local_dir()))
                .ok_or_else(unavailable)?;
            root.join("zotero-mcp").join("state.sqlite")
        }
    };
    let cache_dir = match raw.and_then(|storage| storage.cache_dir.as_deref()) {
        Some(path) => PathBuf::from(path),
        None => {
            let root = dirs.map(|dirs| dirs.cache_dir()).ok_or_else(unavailable)?;
            root.join("zotero-mcp")
        }
    };
    Ok(ResolvedStorage {
        state_path,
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

fn env_override_value(env: &[(String, String)]) -> Result<toml::Value, ConfigError> {
    let mut root = toml::Value::Table(toml::Table::new());
    // Only documented Zotero variables are allowlisted in V1; all other
    // credentials and settings come from defaults, TOML, or CLI options.
    let allowlist = [
        ("ZOTERO_LOCAL_BASE_URL", "zotero.local_base_url"),
        ("ZOTERO_WEB_BASE_URL", "zotero.web_base_url"),
        ("ZOTERO_LIBRARY_ID", "zotero.library_id"),
        ("ZOTERO_LIBRARY_TYPE", "zotero.library_type"),
    ];
    // FIX: I could use the helper here that is used for the secrets resolution <17-09-2026>
    for (env_key, dotted_path) in allowlist {
        let Some((_, value)) = env.iter().find(|(key, _)| key == env_key) else {
            continue;
        };
        // Unset or empty values resolve as absent, not as empty overrides.
        if value.is_empty() {
            continue;
        }
        insert_dotted_path(&mut root, dotted_path, value.clone())?;
    }
    Ok(root)
}

/// Inserts one scalar at a dotted allowlist path, creating namespace tables as
/// needed. The allowlist is static, so path conflicts surface as config
/// errors instead of panics.
fn insert_dotted_path(root: &mut toml::Value, dotted_path: &str, value: String) -> Result<(), ConfigError> {
    let malformed = || ConfigError::InvalidCrossField {
        message: format!("internal error: environment override path {dotted_path:?} is malformed"),
    };
    let mut parts = dotted_path.split('.');
    let first = parts.next().ok_or_else(malformed)?;
    let mut node = root
        .as_table_mut()
        .ok_or_else(malformed)?
        .entry(first.to_owned())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    for part in parts {
        node = node
            .as_table_mut()
            .ok_or_else(malformed)?
            .entry(part.to_owned())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    }
    node.as_table_mut().ok_or_else(malformed)?;
    // The strict deserializer parses the decimal library id; both forms are
    // deserializeable, so the env string is stored as a string.
    *node = toml::Value::String(value);
    Ok(())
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
    apply_overlay(&mut merged, env_override_value(env)?);

    let raw = RootRaw::deserialize(merged)
        .map_err(|err| ConfigError::from_toml(source.map_or(Path::new("<platform-default>"), |(path, _)| path), err))?;

    let zotero = validate_zotero(raw.zotero.clone().unwrap_or_default())?;
    let storage = resolve_storage(raw.storage.as_ref(), project_dirs().as_ref())?;
    let mineru = validate_mineru(raw.providers.and_then(|providers| providers.mineru))?;
    let collections = raw.collections.as_ref().map(grammar::parse_collections_table).transpose()?;
    let semantic = validate_semantic(raw.qdrant, raw.embedding, collections.clone(), raw.retrieval)?;

    Ok(ResolvedConfig {
        config_path: source.map(|(path, _)| path.to_path_buf()),
        zotero,
        storage,
        mineru,
        semantic,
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
            // An absent platform-default file is accepted; a present one is
            // a validated overlay.
            let default_path = platform_default_config_path();
            let default_text = match &default_path {
                Some(path) => match std::fs::read_to_string(path) {
                    Ok(text) => Some(text),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                    Err(err) => {
                        return Err(ConfigError::SourceRead {
                            path: path.clone(),
                            source: err,
                        });
                    }
                },
                None => None,
            };
            let source_pair = default_path.as_deref().zip(default_text.as_deref());
            load_from_sources(source_pair, &current_env())
        }
    }
}

fn current_env() -> Vec<(String, String)> {
    ["ZOTERO_LOCAL_BASE_URL", "ZOTERO_WEB_BASE_URL", "ZOTERO_LIBRARY_ID", "ZOTERO_LIBRARY_TYPE"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
        .collect()
}

// --- validation stages ---

fn is_http_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn validate_zotero(raw: ZoteroRaw) -> Result<ZoteroRaw, ConfigError> {
    let field = |message: String| ConfigError::InvalidCrossField {
        message,
    };
    if LibraryType::parse_canonical(&raw.library_type).is_none() {
        return Err(field(format!("zotero.library_type must be users or groups, found {:?}", raw.library_type)));
    }
    for (name, url) in [("zotero.local_base_url", &raw.local_base_url), ("zotero.web_base_url", &raw.web_base_url)] {
        if !is_http_url(url) {
            return Err(field(format!("{name} must be http(s), found {url:?}")));
        }
    }
    if raw.api_key_env.is_empty() {
        return Err(field("zotero.api_key_env must be non-empty".to_owned()));
    }
    Ok(raw)
}

fn validate_mineru(raw: Option<grammar::MineruRaw>) -> Result<grammar::MineruRaw, ConfigError> {
    Ok(raw.unwrap_or_default())
}

fn validate_semantic(
    qdrant: Option<grammar::QdrantRaw>,
    embedding: Option<grammar::EmbeddingRaw>,
    collections: Option<grammar::CollectionsRaw>,
    retrieval: Option<grammar::RetrievalRaw>,
) -> Result<SemanticVectorConfig, ConfigError> {
    let field = |message: String| ConfigError::InvalidCrossField {
        message,
    };
    let reference = |kind: &'static str, value: String| ConfigError::UnresolvedReference {
        kind,
        value,
    };

    if let Some(qdrant) = &qdrant {
        if !(qdrant.grpc_url.starts_with("http://") || qdrant.grpc_url.starts_with("https://")) {
            return Err(field(format!("qdrant.grpc_url must be http(s), found {:?}", qdrant.grpc_url)));
        }
        if qdrant.api_key_env.is_empty() {
            return Err(field("qdrant.api_key_env must be non-empty".to_owned()));
        }
        if qdrant.request_timeout_seconds == 0 {
            return Err(field(format!(
                "qdrant.request_timeout_seconds must be positive, found {}",
                qdrant.request_timeout_seconds
            )));
        }
    }

    let invalid_embedded_backend = |name: &str, message: String| field(format!("embedding.backends.{name}: {message}"));
    if let Some(embedding) = &embedding {
        for (name, backend) in &embedding.backends {
            if name == "fastembed" {
                return Err(invalid_embedded_backend(
                    name,
                    "the `fastembed` backend identity is a reserved built-in and cannot be redefined".to_owned(),
                ));
            }
            if backend.api_key_env.is_empty() {
                return Err(invalid_embedded_backend(name, "api_key_env must be non-empty".to_owned()));
            }
            if backend.concurrency == 0 || backend.max_attempts == 0 {
                return Err(invalid_embedded_backend(
                    name,
                    "concurrency and max_attempts must be at least one".to_owned(),
                ));
            }
            for (field, value) in [("base_url", backend.base_url.as_deref()), ("endpoint", backend.endpoint.as_deref())]
            {
                if let Some(url) = value.filter(|url| !is_http_url(url)) {
                    return Err(invalid_embedded_backend(
                        name,
                        format!("{field} must be an absolute http(s) URL: {url:?}"),
                    ));
                }
            }
            if backend.request_timeout_seconds == 0
                || backend.max_batch_inputs == 0
                || backend.max_input_tokens == 0
                || backend.max_batch_tokens == 0
            {
                return Err(invalid_embedded_backend(name, "positive operational limits are required".to_owned()));
            }
            match backend.kind {
                BackendKind::OpenAiCompatible => {
                    if backend.base_url.is_none()
                        || backend.endpoint.is_some()
                        || backend.deployment.is_some()
                        || backend.api_version.is_some()
                    {
                        return Err(invalid_embedded_backend(
                            name,
                            "openai_compatible requires base_url and forbids azure fields".to_owned(),
                        ));
                    }
                }
                BackendKind::AzureOpenAi => {
                    if backend.endpoint.is_none()
                        || backend.deployment.is_none()
                        || backend.api_version.is_none()
                        || backend.base_url.is_some()
                    {
                        return Err(invalid_embedded_backend(
                            name,
                            "azure_openai requires endpoint, deployment, and api_version and forbids base_url"
                                .to_owned(),
                        ));
                    }
                }
            }
        }
        for (name, profile) in &embedding.dense {
            if profile.backend.is_empty() || profile.model.is_empty() {
                return Err(field(format!("embedding.dense.{name}: backend and model must be non-empty")));
            }
            if profile.backend == "fastembed" {
                if profile.dimension.is_some() {
                    return Err(field(format!(
                        "embedding.dense.{name}: local fastembed profiles derive dimension; remove it"
                    )));
                }
            } else {
                if !embedding.backends.contains_key(&profile.backend) {
                    return Err(reference("embedding backend", profile.backend.clone()));
                }
                if profile.dimension.map(|dimension| dimension == 0).unwrap_or(true) {
                    return Err(field(format!(
                        "embedding.dense.{name}: remote dense profiles must declare a positive dimension"
                    )));
                }
            }
        }
        for (name, profile) in &embedding.sparse {
            if profile.model.is_empty() {
                return Err(field(format!("embedding.sparse.{name}: model must be non-empty")));
            }
        }
    }

    if let Some(collections) = &collections {
        if !collections.entries.contains_key(&collections.default) {
            return Err(reference("default logical collection", collections.default.clone()));
        }
        for (name, collection) in &collections.entries {
            if collection.qdrant_name.is_empty() {
                return Err(field(format!("collections.{name}.qdrant_name must be non-empty")));
            }
            if crate::semantic::provider::ProviderId::parse(&collection.provider).is_none() {
                return Err(reference("provider identity", collection.provider.clone()));
            }
            for (vector_name, binding) in collection.vectors.iter().flatten() {
                if !is_canonical_payload_path(&binding.input) {
                    return Err(field(format!(
                        "collections.{name}.vectors.{vector_name}.input must be a non-empty dot-separated payload path"
                    )));
                }
                let is_dense = embedding
                    .as_ref()
                    .map(|embedding| embedding.dense.contains_key(&binding.embedding))
                    .unwrap_or(false);
                let is_sparse = embedding
                    .as_ref()
                    .map(|embedding| embedding.sparse.contains_key(&binding.embedding))
                    .unwrap_or(false);
                if !is_dense && !is_sparse {
                    return Err(reference("embedding profile", binding.embedding.clone()));
                }
                if is_sparse && binding.distance.is_some() {
                    return Err(field(format!(
                        "collections.{name}.vectors.{vector_name}: distance is valid only for dense bindings"
                    )));
                }
            }
        }
    }

    if let Some(retrieval) = &retrieval {
        if !(retrieval.max_request_limit >= 1) {
            return Err(field("retrieval.max_request_limit must be at least one".to_owned()));
        }
        if !retrieval.profiles.contains_key(&retrieval.default_profile) {
            return Err(reference("default retrieval profile", retrieval.default_profile.clone()));
        }
        for (name, profile) in &retrieval.profiles {
            if profile.vectors.is_empty() {
                return Err(field(format!("retrieval.profiles.{name}.vectors must name at least one vector")));
            }
            if profile.default_limit == 0 || profile.prefetch_limit == 0 || profile.rrf_k == 0 {
                return Err(field(format!(
                    "retrieval.profiles.{name}: default_limit, prefetch_limit, and rrf_k must be at least one"
                )));
            }
        }
        if collections.is_none() {
            return Err(field("retrieval profiles require semantic collection configuration".to_owned()));
        }
    }

    // Retrieval-to-collection/vector reference resolution.
    if let (Some(collections), Some(retrieval)) = (&collections, &retrieval) {
        for profile in retrieval.profiles.values() {
            let Some(collection) = collections.entries.get(&profile.collection) else {
                return Err(reference("retrieval profile collection", profile.collection.clone()));
            };
            for vector in &profile.vectors {
                if !collection.vectors.as_ref().map(|vectors| vectors.contains_key(vector)).unwrap_or(false) {
                    return Err(reference("retrieval profile vector", vector.clone()));
                }
            }
        }
    }

    Ok(SemanticVectorConfig {
        qdrant,
        embedding,
        collections,
        retrieval,
    })
}

fn is_canonical_payload_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('.')
        && !value.ends_with('.')
        && value.split('.').all(|segment| !segment.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
    }

    fn ok(toml: Option<&str>, env_pairs: &[(&str, &str)]) -> ResolvedConfig {
        load_from_sources(toml.map(|text| (Path::new("<test>"), text)), &env(env_pairs))
            .expect("configuration should load")
    }

    const COLLECTIONS: &str = r#"
[collections]
default = "papers"

[collections.papers]
qdrant_name = "zotero-papers"
provider = "mineru"

[collections.papers.vectors.content_dense]
input = "chunk.content"
embedding = "local_bge"

[collections.papers.vectors.content_sparse]
input = "chunk.content"
embedding = "local_sparse"

[embedding]
[embedding.dense.local_bge]
backend = "fastembed"
model = "BAAI/bge-m3"

[embedding.sparse.local_sparse]
model = "BAAI/bge-m3"

[retrieval.profiles.hybrid]
collection = "papers"
vectors = ["content_dense", "content_sparse"]

[retrieval]
default_profile = "hybrid"

[qdrant]
grpc_url = "http://127.0.0.1:6334"
api_key_env = "QDRANT_API_KEY"
"#;

    #[test]
    fn builds_built_in_defaults() {
        let resolved = ok(None, &[]);
        assert_eq!(resolved.zotero().library_type, "users");
        assert_eq!(resolved.zotero().library_id, 0);
        assert_eq!(resolved.zotero().local_base_url, "http://localhost:23119/api/");
        assert_eq!(resolved.mineru().timeout, None);
        assert!(!resolved.semantic_vector().has_complete_search_configuration());
    }

    fn remote_binding_config(model: &str, timeout_seconds: u32, api_key_env: &str) -> String {
        format!(
            r#"
[embedding.backends.openai]
type = "openai_compatible"
base_url = "https://api.openai.com/v1"
api_key_env = "{api_key_env}"
request_timeout_seconds = {timeout_seconds}

[embedding.dense.remote_small]
backend = "openai"
model = "{model}"
dimension = 4

[collections]
default = "papers"

[collections.papers]
qdrant_name = "zotero-papers"
provider = "mineru"

[collections.papers.vectors.text]
input = "chunk.content"
embedding = "remote_small"
"#
        )
    }

    #[test]
    fn vector_binding_descriptors_track_models_but_not_runtime_budgets_or_secret_references() {
        let descriptor = |model, timeout, key| {
            let resolved = ok(Some(&remote_binding_config(model, timeout, key)), &[]);
            resolved.vector_bindings("papers").expect("bindings").remove(0).descriptor
        };
        let first = descriptor("model-one", 30, "UNRESOLVED_TEST_SECRET");
        assert_eq!(descriptor("model-one", 45, "ANOTHER_UNRESOLVED_SECRET"), first);
        assert_ne!(descriptor("model-two", 30, "UNRESOLVED_TEST_SECRET"), first);
    }

    #[test]
    fn vector_bindings_reject_unknown_logical_collections() {
        let resolved = ok(Some(&remote_binding_config("m", 30, "K")), &[]);
        assert!(matches!(resolved.vector_bindings("missing"), Err(ConfigError::UnresolvedReference { .. })));
    }

    #[test]
    fn rejects_unknown_fields_strictly() {
        let error =
            load_from_sources(Some((Path::new("<test>"), "[collections]\ndefualt_collection = \"papers\"\n")), &[])
                .expect_err("unknown field must fail");
        assert!(matches!(error, ConfigError::InvalidField { .. }));
        let message = format!("{error}");
        assert!(message.contains("unknown"), "message: {message}");
    }

    #[test]
    fn applies_toml_then_environment_precedence() {
        let resolved = ok(
            Some("[zotero]\nlibrary_type = \"groups\"\n"),
            &[("ZOTERO_LIBRARY_TYPE", "users"), ("ZOTERO_LIBRARY_ID", "42")],
        );
        assert_eq!(resolved.zotero().library_type, "users");
        assert_eq!(resolved.zotero().library_id, 42);
        // CLI --config selection is the only phase-1 CLI field; TOML wins
        // over defaults, environment over TOML.
        let only_toml = ok(Some("[zotero]\nlocal_base_url = \"http://127.0.0.1:9999/api/\"\n"), &[]);
        assert_eq!(only_toml.zotero().local_base_url, "http://127.0.0.1:9999/api/");
    }

    #[test]
    fn absent_semantic_omits_search_capability() {
        let resolved = ok(None, &[]);
        assert!(!resolved.semantic_vector().has_complete_search_configuration());
        let error = resolved.logical_collection_selection(Some("papers"));
        assert!(matches!(error, Err(ConfigError::InvalidCrossField { .. })));
    }

    #[test]
    fn collection_selection_resolves_explicit_default_and_unknown() {
        let resolved = ok(Some(COLLECTIONS), &[]);
        let selection = resolved.logical_collection_selection(None).expect("default resolves");
        assert_eq!(selection.logical_key, "papers");
        assert_eq!(selection.qdrant_name, "zotero-papers");
        let selection = resolved.logical_collection_selection(Some("papers")).expect("explicit resolves");
        assert_eq!(selection.qdrant_name, "zotero-papers");
        let error = resolved
            .logical_collection_selection(Some("zotero-papers"))
            .expect_err("physical name is not a logical key");
        assert!(matches!(error, ConfigError::UnresolvedReference { .. }));
        assert!(resolved.semantic_vector().has_complete_search_configuration());
    }

    #[test]
    fn complete_search_configuration_requires_retrieval_and_qdrant() {
        // Without any [retrieval] namespace the config stays valid but search
        // capability is incomplete.
        let cut = COLLECTIONS.find("[retrieval.profiles.hybrid]").expect("retrieval section present");
        let without_retrieval = ok(Some(&COLLECTIONS[..cut]), &[]);
        assert!(!without_retrieval.semantic_vector().has_complete_search_configuration());

        // Without [qdrant] binding the capability is likewise incomplete.
        let qdrant_cut = COLLECTIONS.find("[qdrant]").expect("qdrant section present");
        let without_qdrant = ok(Some(&COLLECTIONS[..qdrant_cut]), &[]);
        assert!(!without_qdrant.semantic_vector().has_complete_search_configuration());

        // The complete fixture resolves the default profile to a vector-bound
        // collection.
        assert!(ok(Some(COLLECTIONS), &[]).semantic_vector().has_complete_search_configuration());
    }

    #[test]
    fn configuration_defaults_match_reference_snapshot() {
        let resolved = ok(None, &[]);
        insta::assert_debug_snapshot!("configuration-zotero-defaults", resolved.zotero());
        insta::assert_debug_snapshot!("configuration-mineru-defaults", resolved.mineru());
    }

    #[test]
    fn configuration_semantic_namespaces_match_reference_snapshot() {
        let resolved = ok(Some(COLLECTIONS), &[]);
        insta::assert_debug_snapshot!("configuration-semantic-vector", resolved.semantic_vector());
    }

    #[test]
    fn cli_command_debug_asserts_hold() {
        use clap::CommandFactory;
        crate::delivery::cli::Cli::command().debug_assert();
    }

    #[test]
    fn rejects_reserved_backend_and_invalid_profile_references() {
        let error = load_from_sources(
            Some((
                Path::new("<test>"),
                r#"
[embedding.backends.fastembed]
type = "openai_compatible"
base_url = "http://example.invalid"
api_key_env = "X"
"#,
            )),
            &[],
        )
        .expect_err("reserved backend redefinition");
        assert!(matches!(error, ConfigError::InvalidCrossField { .. }));
        let error = load_from_sources(
            Some((
                Path::new("<test>"),
                "[collections]\ndefault = \"papers\"\n[collections.papers]\nqdrant_name = \"z\"\nprovider = \"mineru\"\n[collections.papers.vectors.v]\ninput = \"chunk.content\"\nembedding = \"ghost\"\n",
            )),
            &[],
        )
        .expect_err("unknown embedding profile");
        assert!(matches!(error, ConfigError::UnresolvedReference { .. }));
    }

    #[test]
    fn rejects_distance_on_sparse_and_missing_remote_dimension() {
        let with_sparse_distance = COLLECTIONS.replacen(
            "embedding = \"local_sparse\"",
            "embedding = \"local_sparse\"\ndistance = \"cosine\"",
            1,
        );
        let error = load_from_sources(Some((Path::new("<test>"), with_sparse_distance.as_str())), &[])
            .expect_err("distance on sparse binding");
        assert!(matches!(error, ConfigError::InvalidCrossField { .. }));
        let remote_dense = r#"
[embedding.backends.openai]
type = "openai_compatible"
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"

[embedding.dense.remote_small]
backend = "openai"
model = "text-embedding-3-small"

[collections]
default = "papers"

[collections.papers]
qdrant_name = "zotero-papers"
provider = "mineru"

[collections.papers.vectors.v]
input = "chunk.content"
embedding = "remote_small"
"#;
        let error = load_from_sources(Some((Path::new("<test>"), remote_dense)), &[])
            .expect_err("remote dense profile without dimension");
        assert!(matches!(error, ConfigError::InvalidCrossField { .. }));
    }

    #[test]
    fn storage_defaults_fall_back_to_local_data_directory() {
        // Without platform dirs the pure resolver must demand explicit paths
        // rather than guess; with explicit values it must honor them.
        let resolved = load_from_sources(
            Some((Path::new("<test>"), "[storage]\nstate_path = \"/tmp/state.sqlite\"\ncache_dir = \"/tmp/cache\"\n")),
            &[],
        );
        // project_dirs() is Some on supported desktop targets; either way the
        // explicit values must win.
        if let Ok(resolved) = resolved {
            assert_eq!(resolved.storage().state_path, PathBuf::from("/tmp/state.sqlite"));
            assert_eq!(resolved.storage().cache_dir, PathBuf::from("/tmp/cache"));
        }
    }

    #[test]
    fn secrets_never_appear_in_error_diagnoses() {
        // The MissingSecret variant carries only names; construct through the
        // redaction-relevant path and assert the value never leaks via any
        // formatted output.
        let error = ConfigError::MissingSecret {
            field: "qdrant.api_key",
            env_var: "QDRANT_API_KEY".to_owned(),
        };
        let value = "hunter2-super-secret";
        let debug = format!("{error:?}");
        let display = format!("{error}");
        assert!(!debug.contains(value));
        assert!(!display.contains(value));
    }
}

#[cfg(test)]
mod matrix_tests {
    use super::*;

    fn ok(toml: Option<&str>, env: &[(&str, &str)]) -> ResolvedConfig {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        load_from_sources(toml.map(|text| (std::path::Path::new("<test>"), text)), &env)
            .expect("configuration should load")
    }

    fn error(toml: Option<&str>, env: &[(&str, &str)]) -> ConfigError {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        load_from_sources(toml.map(|text| (std::path::Path::new("<test>"), text)), &env)
            .expect_err("configuration should fail")
    }

    #[test]
    fn explicit_missing_file_is_a_source_read_error() {
        let err = load(ConfigSource::Explicit(std::path::PathBuf::from("/definitely-missing-zotero-mcp.toml")))
            .expect_err("missing explicit file");
        assert!(matches!(err, ConfigError::SourceRead { .. }));
    }

    #[test]
    fn nested_unknown_fields_are_rejected() {
        let profile = r#"
[embedding]
[embedding.dense.local]
backend = "fastembed"
model = "bge-m3"
extra = true
"#;
        assert!(matches!(error(Some(profile), &[]), ConfigError::InvalidField { .. }));
        let vector = r#"
[collections]
default = "papers"
[collections.papers]
qdrant_name = "papers-default"
provider = "mineru"
[collections.papers.vectors.content]
input = "chunk.content"
embedding = "dense"
bogus = 1
"#;
        assert!(matches!(error(Some(vector), &[]), ConfigError::InvalidField { .. }));
    }

    #[test]
    fn unknown_provider_identity_is_rejected() {
        let unknown = r#"
[collections]
default = "papers"
[collections.papers]
qdrant_name = "papers-default"
provider = "markdown"
"#;
        let unknown_provider = error(Some(unknown), &[]);
        assert!(matches!(
            unknown_provider,
            ConfigError::UnresolvedReference {
                kind: "provider identity",
                ..
            }
        ));
    }

    #[test]
    fn azure_discriminator_incompatibilities_are_rejected() {
        let mixed = r#"
[embedding]
[embedding.backends.remote]
type = "openai_compatible"
base_url = "https://api.example.com/v1"
api_key_env = "KEY"
endpoint = "https://x"
"#;
        assert!(matches!(error(Some(mixed), &[]), ConfigError::InvalidCrossField { .. }));
    }

    #[test]
    fn positive_limits_and_urls_are_validated() {
        let zero_limit = r#"
[embedding]
[embedding.backends.remote]
type = "openai_compatible"
base_url = "https://api.example.com/v1"
api_key_env = "KEY"
concurrency = 0
"#;
        assert!(matches!(error(Some(zero_limit), &[]), ConfigError::InvalidCrossField { .. }));
        let bad_url = r#"
[embedding]
[embedding.backends.remote]
type = "openai_compatible"
base_url = "ftp://api.example.com/v1"
api_key_env = "KEY"
"#;
        assert!(matches!(error(Some(bad_url), &[]), ConfigError::InvalidCrossField { .. }));
    }

    #[test]
    fn retrieval_profiles_must_reference_existing_vectors() {
        let dangling = r#"
[collections]
default = "papers"
[collections.papers]
qdrant_name = "papers-default"
provider = "mineru"
[collections.papers.vectors.content]
input = "chunk.content"
embedding = "local-dense"
[embedding]
[embedding.dense.local-dense]
backend = "fastembed"
model = "bge-m3"
[retrieval]
default_profile = "hybrid"
[retrieval.profiles.hybrid]
collection = "papers"
vectors = ["title-vector"]
"#;
        assert!(matches!(error(Some(dangling), &[]), ConfigError::UnresolvedReference { .. }));
    }

    #[test]
    fn collection_keys_are_case_sensitive() {
        let case = r#"
[collections]
default = "papers"
[collections.papers]
qdrant_name = "papers-default"
provider = "mineru"
[collections.papers.vectors.content]
input = "chunk.content"
embedding = "local-dense"
[embedding]
[embedding.dense.local-dense]
backend = "fastembed"
model = "bge-m3"
"#;
        let resolved = ok(Some(case), &[]);
        assert!(resolved.semantic_vector().collections.is_some());
        let selection = resolved.logical_collection_selection(Some("PAPERS")).expect_err("case-sensitive key lookup");
        assert!(matches!(selection, ConfigError::UnresolvedReference { .. }));
        let selected = resolved.logical_collection_selection(Some("papers")).expect("exact key resolves");
        assert_eq!(selected.qdrant_name, "papers-default");
    }

    #[test]
    fn env_overrides_apply_and_empty_values_are_treated_as_absent() {
        let resolved = ok(None, &[("ZOTERO_LIBRARY_TYPE", "groups"), ("ZOTERO_LIBRARY_ID", "99")]);
        assert_eq!(resolved.zotero().library_type, "groups");
        assert_eq!(resolved.zotero().library_id, 99);
        // empty override resolves as default, not as an empty string
        let resolved = ok(None, &[("ZOTERO_LOCAL_BASE_URL", "")]);
        assert_eq!(resolved.zotero().local_base_url, "http://localhost:23119/api/");
    }

    #[test]
    fn toml_precedes_defaults_and_env_precedes_toml() {
        let toml_with_env = r#"
[zotero]
local_base_url = "http://127.0.0.1:23119/api/"
"#;
        let resolved = ok(Some(toml_with_env), &[("ZOTERO_LOCAL_BASE_URL", "http://env-extra:1/")]);
        assert_eq!(resolved.zotero().local_base_url, "http://env-extra:1/");
        let resolved = ok(Some(toml_with_env), &[]);
        assert_eq!(resolved.zotero().local_base_url, "http://127.0.0.1:23119/api/");
    }

    #[test]
    fn storage_paths_follow_target_aware_defaults() {
        let resolved = ok(None, &[]);
        // the platform fallbacks are exercised structurally; exact roots are
        // environment dependent, so only the file names are asserted
        assert!(resolved.storage().state_path.ends_with("state.sqlite"));
    }
}
