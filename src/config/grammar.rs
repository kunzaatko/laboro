//! Strict typed raw configuration grammar (V1 TOML namespaces).
//!
//! Every user-facing struct uses strict unknown-field handling and
//! case-sensitive namespaced keys. Fallible cross-field checks are validated
//! during resolution, not here.

use reqwest::Url;
use serde::Deserialize;

use crate::semantic::embedding::EmbedPart;
use crate::semantic::enrich::Target;
use crate::semantic::mineru::chunker::BibliographyPolicy;
use crate::semantic::mineru::{MineruOcrMode, MineruTier};
use crate::semantic::qdrant::DEFAULT_KEYWORD_STOPWORDS;
use crate::semantic::search::{DEFAULT_CANDIDATES, SearchMode};
use crate::zotero::indexing_source::LibraryType;

/// Whole-root TOML view.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRaw {
    /// Always present: the built-in defaults supply the base URLs.
    pub(crate) zotero: ZoteroRaw,
    #[serde(default)]
    pub(crate) storage: Option<StorageRaw>,
    /// Always present: the built-in defaults supply the server URL.
    pub(crate) mineru: MineruRaw,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) chunking: Option<ChunkingRaw>,
    /// Absent until configured: `model` has no default.
    #[serde(default)]
    pub(crate) embedding: Option<EmbeddingRaw>,
    /// Absent means enrichment is disabled: `model` has no default.
    #[serde(default)]
    pub(crate) enrichment: Option<EnrichmentRaw>,
    #[serde(default)]
    pub(crate) qdrant: Option<QdrantRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) search: Option<SearchRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) translator: Option<TranslatorRaw>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ZoteroRaw {
    #[serde(default = "default_library_type")]
    pub(crate) library_type: LibraryType,
    #[serde(default = "default_library_id", deserialize_with = "u64_or_decimal")]
    pub(crate) library_id: u64,
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) local_base_url: Url,
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) web_base_url: Url,
    #[serde(default = "default_api_key_env")]
    pub(crate) api_key_env: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StorageRaw {
    #[serde(default)]
    pub(crate) cache_dir: Option<String>,
}

/// The `[mineru]` namespace describes a separately operated MinerU API server;
/// there is no executable, argument passthrough or uvx setting.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MineruRaw {
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) url: Url,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    #[serde(default)]
    pub(crate) tier: Option<MineruTier>,
    #[serde(default)]
    pub(crate) ocr_mode: MineruOcrMode,
    #[serde(default = "default_mineru_timeout_seconds")]
    pub(crate) timeout_seconds: u64,
    #[serde(default = "default_mineru_poll_interval_ms")]
    pub(crate) poll_interval_ms: u64,
    /// MinerU tasks in flight.
    #[serde(default = "default_mineru_concurrency")]
    pub(crate) concurrency: usize,
}

/// The `[embedding]` namespace: one OpenAI-compatible embeddings endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmbeddingRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) base_url: Option<Url>,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    #[serde(default)]
    pub(crate) dimensions: Option<u32>,
    #[serde(default = "default_embedding_batch_size")]
    pub(crate) batch_size: usize,
    /// Embedding requests in flight across all attachments.
    #[serde(default = "default_request_concurrency")]
    pub(crate) concurrency: usize,
    /// Prepended to query texts before embedding (instruction-tuned models).
    #[serde(default)]
    pub(crate) query_prefix: String,
    /// Prepended to document texts before embedding (instruction-tuned models).
    #[serde(default)]
    pub(crate) document_prefix: String,
    /// Parts composed into the embedded text besides the chunk text.
    #[serde(default = "default_embed_parts")]
    pub(crate) embed_parts: Vec<EmbedPart>,
}

/// The `[enrichment]` namespace: one OpenAI-compatible chat endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichmentRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) base_url: Option<Url>,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    #[serde(default = "default_enrichment_targets")]
    pub(crate) targets: Vec<Target>,
    #[serde(default = "default_enrichment_window_chars")]
    pub(crate) window_chars: usize,
    #[serde(default = "default_enrichment_timeout_seconds")]
    pub(crate) timeout_seconds: u64,
    /// Chat requests in flight across all attachments.
    #[serde(default = "default_request_concurrency")]
    pub(crate) concurrency: usize,
}

/// The `[chunking]` namespace: element policy and chunk sizes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChunkingRaw {
    /// Block types discarded before chunking.
    #[serde(default = "default_chunking_drop")]
    pub(crate) drop: Vec<String>,
    #[serde(default)]
    pub(crate) bibliography: BibliographyPolicy,
    #[serde(default = "default_target_chars")]
    pub(crate) target_chars: usize,
    #[serde(default = "default_max_chars")]
    pub(crate) max_chars: usize,
    #[serde(default = "default_min_chars")]
    pub(crate) min_chars: usize,
}

impl Default for ChunkingRaw {
    fn default() -> Self {
        Self {
            drop: default_chunking_drop(),
            bibliography: BibliographyPolicy::default(),
            target_chars: default_target_chars(),
            max_chars: default_max_chars(),
            min_chars: default_min_chars(),
        }
    }
}

/// The `[qdrant]` namespace: one collection per configuration file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QdrantRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) url: Option<Url>,
    #[serde(default)]
    pub(crate) collection: Option<String>,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
}

/// How `[search].fusion` combines dense and keyword candidates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FusionRaw {
    #[default]
    Rrf,
    Dbsf,
}

/// The `[search]` namespace: retrieval mode, fusion and the BM25 index settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchRaw {
    #[serde(default)]
    pub(crate) mode: SearchMode,
    #[serde(default)]
    pub(crate) fusion: FusionRaw,
    /// Only with `fusion = "rrf"`; Qdrant's default applies when unset.
    #[serde(default)]
    pub(crate) rrf_k: Option<u32>,
    #[serde(default = "default_candidates")]
    pub(crate) candidates: u64,
    #[serde(default = "default_keyword_language")]
    pub(crate) keyword_language: String,
    #[serde(default = "default_keyword_stopwords")]
    pub(crate) keyword_stopwords: Vec<String>,
}

impl Default for SearchRaw {
    fn default() -> Self {
        Self {
            mode: SearchMode::default(),
            fusion: FusionRaw::default(),
            rrf_k: None,
            candidates: default_candidates(),
            keyword_language: default_keyword_language(),
            keyword_stopwords: default_keyword_stopwords(),
        }
    }
}

/// The `[translator]` namespace: a separately operated Zotero translation server.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TranslatorRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) base_url: Option<Url>,
    /// Per lookup.
    #[serde(default = "default_translator_timeout_seconds")]
    pub(crate) timeout_seconds: u64,
    /// Lookups in flight.
    #[serde(default = "default_translator_concurrency")]
    pub(crate) concurrency: usize,
}

impl Default for TranslatorRaw {
    fn default() -> Self {
        Self {
            base_url: None,
            timeout_seconds: default_translator_timeout_seconds(),
            concurrency: default_translator_concurrency(),
        }
    }
}

// --- built-in Zotero defaults (lowest precedence) ---

pub(crate) fn default_library_type() -> LibraryType {
    LibraryType::Users
}

pub(crate) fn default_library_id() -> u64 {
    0
}

fn default_candidates() -> u64 {
    DEFAULT_CANDIDATES
}

fn default_keyword_language() -> String {
    crate::semantic::qdrant::KeywordConfig::default().language
}

fn default_keyword_stopwords() -> Vec<String> {
    DEFAULT_KEYWORD_STOPWORDS.iter().map(|word| (*word).to_owned()).collect()
}

fn default_translator_timeout_seconds() -> u64 {
    crate::zotero::translation::DEFAULT_TIMEOUT_SECONDS
}

fn default_translator_concurrency() -> usize {
    crate::zotero::translation::DEFAULT_CONCURRENCY
}

fn default_mineru_concurrency() -> usize {
    2
}

fn default_request_concurrency() -> usize {
    4
}

fn default_embedding_batch_size() -> usize {
    32
}

fn default_embed_parts() -> Vec<EmbedPart> {
    vec![EmbedPart::Title, EmbedPart::Headings, EmbedPart::Enrichment]
}

fn default_enrichment_targets() -> Vec<Target> {
    vec![Target::Context, Target::Equations]
}

fn default_enrichment_window_chars() -> usize {
    6000
}

fn default_enrichment_timeout_seconds() -> u64 {
    120
}

fn default_chunking_drop() -> Vec<String> {
    crate::semantic::mineru::chunker::ChunkingConfig::default().drop
}

fn default_target_chars() -> usize {
    crate::semantic::mineru::chunker::ChunkingConfig::default().target_chars
}

fn default_max_chars() -> usize {
    crate::semantic::mineru::chunker::ChunkingConfig::default().max_chars
}

fn default_min_chars() -> usize {
    crate::semantic::mineru::chunker::ChunkingConfig::default().min_chars
}

fn default_mineru_timeout_seconds() -> u64 {
    1800
}

fn default_mineru_poll_interval_ms() -> u64 {
    1000
}

pub(crate) fn default_api_key_env() -> String {
    "ZOTERO_API_KEY".to_owned()
}

/// Parses an absolute URL. The error never echoes the value: URLs may embed credentials.
/// (`url::Url` has no serde support enabled, so it is parsed from a string here.)
pub(crate) fn absolute_url<'de, D>(deserializer: D) -> Result<Url, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    String::deserialize(deserializer)?.parse().map_err(|_| Error::custom("must be an absolute URL"))
}

fn optional_absolute_url<'de, D>(deserializer: D) -> Result<Option<Url>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    absolute_url(deserializer).map(Some)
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
