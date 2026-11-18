//! Strict typed raw configuration grammar (V1 TOML namespaces).
//!
//! Every user-facing struct uses strict unknown-field handling and
//! case-sensitive namespaced keys. Fallible cross-field checks are validated
//! during resolution, not here. The Zotero, provider, and storage namespaces
//! are owned by this change; the embedding, Qdrant, named-collection, and
//! retrieval namespace structs follow the coordinated change's documented
//! grammar and are composed here until that change owns their namespace-local
//! validation.

use std::collections::BTreeMap;

use super::ConfigError;

use serde::Deserialize;

/// Whole-root TOML view. Every namespace is optional; a missing namespace
/// disables that capability's semantic/vector surface without disabling
/// strict parsing of anything present.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRaw {
    #[serde(default)]
    pub(crate) zotero: Option<ZoteroRaw>,
    #[serde(default)]
    pub(crate) storage: Option<StorageRaw>,
    #[serde(default)]
    pub(crate) providers: Option<ProvidersRaw>,
    #[serde(default)]
    pub(crate) qdrant: Option<QdrantRaw>,
    #[serde(default)]
    pub(crate) embedding: Option<EmbeddingRaw>,
    /// Raw table, parsed by [`parse_collections_table`] (serde flatten does
    /// not support dynamic TOML subtables).
    #[serde(default)]
    pub(crate) collections: Option<toml::Table>,
    #[serde(default)]
    pub(crate) retrieval: Option<RetrievalRaw>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ZoteroRaw {
    #[serde(default = "default_library_type")]
    pub(crate) library_type: String,
    #[serde(default = "default_library_id", deserialize_with = "u64_or_decimal")]
    pub(crate) library_id: u64,
    #[serde(default = "default_local_base_url")]
    pub(crate) local_base_url: String,
    #[serde(default = "default_web_base_url")]
    pub(crate) web_base_url: String,
    #[serde(default = "default_api_key_env")]
    pub(crate) api_key_env: String,
}

impl Default for ZoteroRaw {
    fn default() -> Self {
        Self {
            library_type: default_library_type(),
            library_id: default_library_id(),
            local_base_url: default_local_base_url(),
            web_base_url: default_web_base_url(),
            api_key_env: default_api_key_env(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StorageRaw {
    #[serde(default)]
    pub(crate) state_path: Option<String>,
    #[serde(default)]
    pub(crate) cache_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProvidersRaw {
    #[serde(default)]
    pub(crate) mineru: Option<MineruRaw>,
}

/// The pinned MinerU namespace never exposes an executable/program override;
/// the application-owned pinned `uvx` invocation is fixed.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MineruRaw {
    #[serde(default)]
    pub(crate) extra_args: Vec<String>,
    /// `0` (the default) means no application-imposed execution deadline.
    #[serde(default)]
    pub(crate) timeout_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QdrantRaw {
    pub(crate) grpc_url: String,
    pub(crate) api_key_env: String,
    #[serde(default = "default_qdrant_timeout")]
    pub(crate) request_timeout_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmbeddingRaw {
    #[serde(default)]
    pub(crate) backends: BTreeMap<String, EmbeddingBackendRaw>,
    #[serde(default)]
    pub(crate) dense: BTreeMap<String, DenseProfileRaw>,
    #[serde(default)]
    pub(crate) sparse: BTreeMap<String, SparseProfileRaw>,
}

/// One remote embedding backend. `type` strictly discriminates which
/// endpoint/deployment fields are allowed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmbeddingBackendRaw {
    #[serde(rename = "type")]
    pub(crate) kind: BackendKind,
    pub(crate) api_key_env: String,
    #[serde(default)]
    pub(crate) base_url: Option<String>,
    #[serde(default)]
    pub(crate) endpoint: Option<String>,
    #[serde(default)]
    pub(crate) deployment: Option<String>,
    #[serde(default)]
    pub(crate) api_version: Option<String>,
    #[serde(default = "default_remote_timeout")]
    pub(crate) request_timeout_seconds: u64,
    #[serde(default = "default_remote_concurrency")]
    pub(crate) concurrency: u64,
    #[serde(default = "default_remote_attempts")]
    pub(crate) max_attempts: u64,
    #[serde(default = "default_remote_batch_inputs")]
    pub(crate) max_batch_inputs: u64,
    #[serde(default = "default_remote_input_tokens")]
    pub(crate) max_input_tokens: u64,
    #[serde(default = "default_remote_batch_tokens")]
    pub(crate) max_batch_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) enum BackendKind {
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    #[serde(rename = "azure_openai")]
    AzureOpenAi,
}

/// `fastembed` is a reserved built-in backend identity; local dense profiles
/// derive dimension, remote dense profiles reference a named backend and
/// declare one.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DenseProfileRaw {
    pub(crate) backend: String,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) dimension: Option<u64>,
}

/// Sparse profiles are FastEmbed-owned in V1 and declare only a model.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SparseProfileRaw {
    pub(crate) model: String,
}

/// Declared semantic-vector collections: the scalar `default` plus dynamic
/// named-collection subtables.
///
/// `toml` cannot combine serde `flatten` with dynamic subtables (they surface
/// as "unknown field" errors), so the parent table is parsed manually by
/// [`parse_collections_table`]; each entry value is still strictly typed and
/// unknown fields inside entries fail against [`CollectionRaw`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CollectionsRaw {
    pub(crate) default: String,
    pub(crate) entries: BTreeMap<String, CollectionRaw>,
}

/// Parses the raw `[collections]` table: the required `default` scalar plus
/// one [`CollectionRaw`] entry per collection subtable.
pub(crate) fn parse_collections_table(table: &toml::Table) -> Result<CollectionsRaw, ConfigError> {
    let default = table.get("default").and_then(toml::Value::as_str).ok_or_else(|| ConfigError::InvalidField {
        message: "missing required `default` logical collection key in [collections]".into(),
    })?;
    let mut entries = BTreeMap::new();
    for (key, value) in table {
        if key == "default" {
            continue;
        }
        let collection = CollectionRaw::deserialize(value.clone()).map_err(|error| ConfigError::InvalidField {
            message: format!("invalid [collections.{key}] entry: {error}"),
        })?;
        entries.insert(key.clone(), collection);
    }
    Ok(CollectionsRaw {
        default: default.to_owned(),
        entries,
    })
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CollectionRaw {
    pub(crate) qdrant_name: String,
    pub(crate) provider: String,
    #[serde(default)]
    pub(crate) vectors: Option<BTreeMap<String, VectorBindingRaw>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VectorBindingRaw {
    pub(crate) input: String,
    pub(crate) embedding: String,
    #[serde(default = "default_vector_required")]
    pub(crate) required: bool,
    #[serde(default)]
    pub(crate) distance: Option<DistanceKind>,
}

impl VectorBindingRaw {
    /// The effective Qdrant distance: the grammar default for dense vectors
    /// is `cosine` when omitted. Sparse vectors never carry a distance (the
    /// loader rejects that combination during validation), so `dense=false`
    /// yields `None`.
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn effective_distance(&self, dense: bool) -> Option<DistanceKind> {
        if dense {
            Some(self.distance.unwrap_or(DistanceKind::Cosine))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DistanceKind {
    Cosine,
    Euclidean,
    Dot,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetrievalRaw {
    pub(crate) default_profile: String,
    #[serde(default = "default_max_request_limit")]
    pub(crate) max_request_limit: u64,
    #[serde(default)]
    pub(crate) profiles: BTreeMap<String, RetrievalProfileRaw>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RetrievalProfileRaw {
    pub(crate) collection: String,
    pub(crate) vectors: Vec<String>,
    #[serde(default = "default_retrieval_limit")]
    pub(crate) default_limit: u64,
    #[serde(default = "default_retrieval_prefetch")]
    pub(crate) prefetch_limit: u64,
    #[serde(default = "default_retrieval_rrf_k")]
    pub(crate) rrf_k: u64,
}

// --- built-in defaults (lowest precedence) ---

pub(crate) fn default_library_type() -> String {
    "users".to_owned()
}

pub(crate) fn default_library_id() -> u64 {
    0
}

pub(crate) fn default_local_base_url() -> String {
    "http://localhost:23119/api/".to_owned()
}

pub(crate) fn default_web_base_url() -> String {
    "https://api.zotero.org".to_owned()
}

pub(crate) fn default_api_key_env() -> String {
    "ZOTERO_API_KEY".to_owned()
}

pub(crate) fn default_qdrant_timeout() -> u64 {
    30
}

pub(crate) fn default_remote_timeout() -> u64 {
    60
}

pub(crate) fn default_remote_concurrency() -> u64 {
    4
}

pub(crate) fn default_remote_attempts() -> u64 {
    3
}

pub(crate) fn default_remote_batch_inputs() -> u64 {
    128
}

pub(crate) fn default_remote_input_tokens() -> u64 {
    8000
}

pub(crate) fn default_remote_batch_tokens() -> u64 {
    250000
}

pub(crate) fn default_vector_required() -> bool {
    true
}

pub(crate) fn default_max_request_limit() -> u64 {
    50
}

pub(crate) fn default_retrieval_limit() -> u64 {
    10
}

pub(crate) fn default_retrieval_prefetch() -> u64 {
    20
}

pub(crate) fn default_retrieval_rrf_k() -> u64 {
    2
}

fn u64_or_decimal<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let value = toml::Value::deserialize(deserializer)?;
    match value {
        toml::Value::Integer(int) if int >= 0 => {
            u64::try_from(int).map_err(|err| Error::custom(format!("library id out of range: {err}")))
        }
        toml::Value::String(text) => text
            .trim()
            .parse::<u64>()
            .map_err(|err| Error::custom(format!("library id must be a decimal number: {err}"))),
        other => Err(Error::custom(format!("library id must be a decimal string or integer, found {other:?}"))),
    }
}
