//! Strict typed raw configuration grammar (V1 TOML namespaces).
//!
//! Every user-facing struct uses strict unknown-field handling and
//! case-sensitive namespaced keys. Fallible cross-field checks are validated
//! during resolution, not here.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use reqwest::Url;
use serde::Deserialize;

use crate::semantic::embedding::EmbeddingApi;
use crate::semantic::mineru::chunker::BibliographyPolicy;
use crate::semantic::mineru::{MineruOcrMode, MineruTier};
use crate::semantic::profiles::{ContextPart, ElementPart, Level, RerankText};
use crate::semantic::rerank::RerankApi;
use crate::zotero::driver::WriteBackend;
use crate::zotero::indexing_source::LibraryType;

/// Whole-root TOML view.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRaw {
    /// Always present: the built-in defaults supply the base URLs.
    pub(crate) zotero: ZoteroRaw,
    #[serde(default)]
    pub(crate) storage: Option<StorageRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) mcp: Option<McpRaw>,
    /// Always present: the built-in defaults supply the server URL.
    pub(crate) mineru: MineruRaw,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) chunking: Option<ChunkingRaw>,
    /// Named embedding endpoints, `[embeddings.NAME]`.
    #[serde(default)]
    pub(crate) embeddings: BTreeMap<String, EmbeddingRaw>,
    /// Named vectors, `[vectors.NAME]`.
    #[serde(default)]
    pub(crate) vectors: BTreeMap<String, VectorRaw>,
    /// Named indexes (one Qdrant collection each), `[indexes.NAME]`.
    #[serde(default)]
    pub(crate) indexes: BTreeMap<String, IndexRaw>,
    /// Named chat models, `[models.NAME]`.
    #[serde(default)]
    pub(crate) models: BTreeMap<String, ModelRaw>,
    /// `[enrichment.TARGET]` tables; enrichment is disabled without any.
    #[serde(default)]
    pub(crate) enrichment: Option<EnrichmentRaw>,
    #[serde(default)]
    pub(crate) qdrant: Option<QdrantRaw>,
    /// Named reranking endpoints, `[rerankers.NAME]`.
    #[serde(default)]
    pub(crate) rerankers: BTreeMap<String, RerankerRaw>,
    /// `[retrieval]` with its `[retrieval.NAME]` profiles.
    #[serde(default)]
    pub(crate) retrieval: Option<RetrievalRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) translator: Option<TranslatorRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) tags: Option<TagsRaw>,
    /// Optional: every key has a default.
    #[serde(default)]
    pub(crate) usage: Option<UsageRaw>,
}

/// Keys earlier releases accepted, as `(path, release that removed it, what to do)`; `*` matches
/// any table name. None of them is valid now, so a match is reported instead of the unknown key.
const REMOVED_KEYS: &[(&str, &str, &str)] = &[
    ("embedding", "0.7.0", "use [embeddings.NAME], [vectors.NAME] and [indexes.NAME]"),
    ("search", "0.7.0", "use [retrieval.NAME] profiles"),
    ("qdrant.collection", "0.7.0", "use [indexes.NAME].collection"),
    ("mineru.timeout_seconds", "0.11.0", "use parse_timeout"),
    ("embeddings.*.price_per_million_tokens", "0.11.0", "use price.input"),
    ("rerankers.*.price_per_million_tokens", "0.11.0", "use price.input"),
    ("rerankers.*.price_per_thousand_searches", "0.11.0", "use price.searches"),
    ("enrichment.price_per_million_input_tokens", "0.11.0", "use [models.NAME].price"),
    ("enrichment.price_per_million_output_tokens", "0.11.0", "use [models.NAME].price"),
    ("enrichment.price_per_million_cached_input_tokens", "0.11.0", "use [models.NAME].price"),
    ("enrichment.price_per_million_cache_write_tokens", "0.11.0", "use [models.NAME].price"),
    ("enrichment.model", "0.12.0", "define [models.NAME] and name it in [enrichment.TARGET].model"),
    ("enrichment.base_url", "0.12.0", "move it to [models.NAME]"),
    ("enrichment.api_key_env", "0.12.0", "move it to [models.NAME]"),
    ("enrichment.timeout_seconds", "0.12.0", "move it to [models.NAME]"),
    ("enrichment.concurrency", "0.12.0", "move it to [models.NAME]"),
    ("enrichment.price", "0.12.0", "move it to [models.NAME]"),
    ("enrichment.targets", "0.12.0", "use one [enrichment.TARGET] table per target"),
    ("enrichment.window_chars", "0.12.0", "move it to [enrichment.TARGET]"),
    ("retrieval.*.group_by_item", "0.12.0", "delete it"),
];

/// The first removed key the configuration sets, as `(its path, release, what to do)`.
pub(crate) fn removed_key(root: &toml::Value) -> Option<(String, &'static str, &'static str)> {
    REMOVED_KEYS.iter().find_map(|&(pattern, version, action)| {
        find_path(root, &pattern.split('.').collect::<Vec<_>>(), String::new()).map(|key| (key, version, action))
    })
}

/// The concrete path of the first key matching `pattern` below `value`.
fn find_path(value: &toml::Value, pattern: &[&str], prefix: String) -> Option<String> {
    let Some((&segment, rest)) = pattern.split_first() else {
        return Some(prefix);
    };
    let table = value.as_table()?;
    let join = |key: &str| {
        if prefix.is_empty() {
            key.to_owned()
        } else {
            format!("{prefix}.{key}")
        }
    };
    if segment == "*" {
        table.iter().find_map(|(key, child)| find_path(child, rest, join(key)))
    } else {
        find_path(table.get(segment)?, rest, join(segment))
    }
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
    /// Where writes go: `auto` (the local API when it can write, else the web API), `local` or
    /// `web`. The `--write-backend` flag overrides it.
    #[serde(default)]
    pub(crate) write_backend: WriteBackend,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StorageRaw {
    #[serde(default)]
    pub(crate) cache_dir: Option<String>,
}

/// The `[mcp]` namespace: how `laboro mcp` is served.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct McpRaw {
    #[serde(default)]
    pub(crate) transport: McpTransport,
    /// A loopback IP address and port (HTTP only).
    #[serde(default = "default_mcp_bind")]
    pub(crate) bind: SocketAddr,
    /// The endpoint path (HTTP only).
    #[serde(default = "default_mcp_path")]
    pub(crate) path: String,
    /// The most characters one content response (a document, a section, pages) returns.
    #[serde(default = "default_max_response_chars")]
    pub(crate) max_response_chars: usize,
    /// Log every tool call and resource read to `<cache_dir>/mcp-calls.jsonl`.
    #[serde(default)]
    pub(crate) log_calls: bool,
}

impl Default for McpRaw {
    fn default() -> Self {
        Self {
            transport: McpTransport::default(),
            bind: default_mcp_bind(),
            path: default_mcp_path(),
            max_response_chars: default_max_response_chars(),
            log_calls: false,
        }
    }
}

/// `[mcp].transport` and `laboro mcp --transport`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum McpTransport {
    // Plain comments: doc comments would become `--help` text.
    // JSON-RPC over stdin and stdout; the client starts the server.
    #[default]
    Stdio,
    // MCP Streamable HTTP on a loopback address.
    Http,
}

const fn default_mcp_bind() -> SocketAddr {
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 23120)
}

const fn default_max_response_chars() -> usize {
    super::DEFAULT_MAX_RESPONSE_CHARS
}

fn default_mcp_path() -> String {
    "/mcp".to_owned()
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
    #[serde(default)]
    pub(crate) parse_timeout: ParseTimeoutRaw,
    #[serde(default = "default_mineru_poll_interval_ms")]
    pub(crate) poll_interval_ms: u64,
    /// MinerU tasks in flight.
    #[serde(default = "default_mineru_concurrency")]
    pub(crate) concurrency: usize,
}

/// `[mineru].parse_timeout`: seconds MinerU may parse one document once it runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParseTimeoutRaw {
    #[serde(default = "default_parse_seconds_per_page")]
    pub(crate) per_page: u64,
    #[serde(default = "default_parse_seconds_minimum")]
    pub(crate) minimum: u64,
}

impl Default for ParseTimeoutRaw {
    fn default() -> Self {
        Self {
            per_page: default_parse_seconds_per_page(),
            minimum: default_parse_seconds_minimum(),
        }
    }
}

/// One `[embeddings.NAME]`: an embedding endpoint and model.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmbeddingRaw {
    #[serde(default)]
    pub(crate) api: EmbeddingApi,
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) base_url: Option<Url>,
    pub(crate) model: ModelIdRaw,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    pub(crate) dimensions: u32,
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
    /// Whether the endpoint embeds images (`type = "image"` vectors).
    #[serde(default)]
    pub(crate) image: bool,
    /// Images with more pixels get no image vector (a provider's limit).
    #[serde(default)]
    pub(crate) max_image_pixels: Option<u64>,
    /// Image files with more bytes get no image vector (a provider's limit).
    #[serde(default)]
    pub(crate) max_image_bytes: Option<u64>,
    /// A chunk text over it (estimated) leaves out context lines (a provider's limit).
    #[serde(default)]
    pub(crate) max_input_tokens: Option<u64>,
    /// Reporting only.
    #[serde(default)]
    pub(crate) price: Option<EmbeddingPriceRaw>,
}

/// `[embeddings.NAME].price`: US dollars per million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmbeddingPriceRaw {
    #[serde(default)]
    pub(crate) input: Option<f64>,
    /// Per million image tokens; default: the input price.
    #[serde(default)]
    pub(crate) image: Option<f64>,
}

/// `[vectors.NAME].type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum VectorTypeRaw {
    Dense,
    Bm25,
    /// A dense vector of a figure's image, through an endpoint with `image = true`.
    Image,
}

/// One `[vectors.NAME]`: what one named vector holds. Level-specific keys are checked during
/// resolution, so that errors can name the key and the level.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VectorRaw {
    pub(crate) r#type: VectorTypeRaw,
    pub(crate) level: Level,
    /// Dense only: the `[embeddings.NAME]` that embeds the text.
    #[serde(default)]
    pub(crate) embedding: Option<String>,
    /// Chunk level: MinerU block types whose content is embedded; default all kept.
    #[serde(default)]
    pub(crate) blocks: Option<Vec<String>>,
    /// Chunk and element levels: context lines before the content.
    #[serde(default)]
    pub(crate) context: Option<Vec<ContextPart>>,
    /// Element levels: what of the element is embedded; default content and description.
    #[serde(default)]
    pub(crate) parts: Option<Vec<ElementPart>>,
    /// Document level: Zotero fields, one labelled line each.
    #[serde(default)]
    pub(crate) fields: Option<Vec<String>>,
    /// BM25 only: Snowball language or `none`.
    #[serde(default)]
    pub(crate) language: Option<String>,
    /// BM25 only: extra stopwords.
    #[serde(default)]
    pub(crate) stopwords: Option<Vec<String>>,
}

/// One `[indexes.NAME]`: a Qdrant collection and its vectors.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IndexRaw {
    pub(crate) collection: String,
    pub(crate) vectors: Vec<String>,
    /// Overrides of `[chunking]` keys for this index.
    #[serde(default)]
    pub(crate) chunking: Option<ChunkingOverrideRaw>,
}

/// `[indexes.NAME].chunking`: any `[chunking]` key.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChunkingOverrideRaw {
    #[serde(default)]
    pub(crate) drop: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) bibliography: Option<BibliographyPolicy>,
    #[serde(default)]
    pub(crate) target_chars: Option<usize>,
    #[serde(default)]
    pub(crate) max_chars: Option<usize>,
    #[serde(default)]
    pub(crate) min_chars: Option<usize>,
}

/// One `[rerankers.NAME]`: a reranking endpoint.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RerankerRaw {
    #[serde(default)]
    pub(crate) api: RerankApi,
    #[serde(deserialize_with = "absolute_url")]
    pub(crate) base_url: Url,
    pub(crate) model: ModelIdRaw,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    /// Requests in flight.
    #[serde(default = "default_request_concurrency")]
    pub(crate) concurrency: usize,
    /// Reporting only; providers bill searches or tokens.
    #[serde(default)]
    pub(crate) price: Option<RerankerPriceRaw>,
    /// Default relevance threshold of the profiles reranking with it.
    #[serde(default)]
    pub(crate) min_relevance: Option<f64>,
}

/// `[rerankers.NAME].price`: US dollars per thousand searches and per million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RerankerPriceRaw {
    #[serde(default)]
    pub(crate) searches: Option<f64>,
    #[serde(default)]
    pub(crate) input: Option<f64>,
}

/// A `model` key: `"ID"`, or `{ id = "ID", cache_as = "NAME" }` where `cache_as` names the model
/// for the caches and fingerprints instead of the endpoint and `id`, so another name or provider
/// of the same model keeps what was cached.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelIdRaw {
    pub(crate) id: String,
    pub(crate) cache_as: Option<String>,
}

/// The table form of a `model` key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelTableRaw {
    id: String,
    #[serde(default)]
    cache_as: Option<String>,
}

impl<'de> Deserialize<'de> for ModelIdRaw {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;
        match toml::Value::deserialize(deserializer)? {
            toml::Value::String(id) => Ok(Self {
                id,
                cache_as: None,
            }),
            value @ toml::Value::Table(_) => {
                let table = ModelTableRaw::deserialize(value).map_err(|error| Error::custom(error.message()))?;
                Ok(Self {
                    id: table.id,
                    cache_as: table.cache_as,
                })
            }
            _ => Err(Error::custom("model must be a model ID or { id = \"ID\", cache_as = \"NAME\" }")),
        }
    }
}

/// `[retrieval]`: `default` and one table per profile. Profile names are table keys, so the
/// namespace is read as a map and each profile is parsed strictly.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RetrievalRaw {
    pub(crate) default: Option<String>,
    /// Every key except `default`: `[retrieval.NAME]`.
    pub(crate) profiles: BTreeMap<String, ProfileRaw>,
}

impl<'de> Deserialize<'de> for RetrievalRaw {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error;
        let table = BTreeMap::<String, toml::Value>::deserialize(deserializer)?;
        let mut raw = Self {
            default: None,
            profiles: BTreeMap::new(),
        };
        for (key, value) in table {
            match (key.as_str(), value) {
                ("default", toml::Value::String(name)) => raw.default = Some(name),
                ("default", _) => return Err(Error::custom("retrieval.default must be a profile name")),
                (_, value @ toml::Value::Table(_)) => {
                    let profile = ProfileRaw::deserialize(value)
                        .map_err(|error| Error::custom(format!("retrieval.{key}: {}", error.message())))?;
                    raw.profiles.insert(key, profile);
                }
                (_, _) => {
                    return Err(Error::custom(format!(
                        "unknown field `retrieval.{key}`: [retrieval] takes `default` and [retrieval.NAME] profile tables"
                    )));
                }
            }
        }
        Ok(raw)
    }
}

/// How a profile fuses several prefetches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FusionRaw {
    Rrf,
    Dbsf,
}

/// One `[retrieval.NAME]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProfileRaw {
    pub(crate) description: String,
    pub(crate) index: String,
    pub(crate) prefetch: Vec<PrefetchRaw>,
    #[serde(default)]
    pub(crate) fusion: Option<FusionRaw>,
    /// Only with `fusion = "rrf"`; Qdrant's default applies when unset.
    #[serde(default)]
    pub(crate) rrf_k: Option<u32>,
    /// Only with `fusion = "rrf"`: one weight per prefetch, in prefetch order.
    #[serde(default)]
    pub(crate) rrf_weights: Option<Vec<f64>>,
    #[serde(default)]
    pub(crate) rerank: Option<RerankStageRaw>,
    #[serde(default)]
    pub(crate) documents: Option<DocumentsRaw>,
}

/// One entry of `prefetch`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PrefetchRaw {
    pub(crate) vector: String,
    #[serde(default = "default_candidates")]
    pub(crate) candidates: u64,
}

/// A profile's `rerank`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RerankStageRaw {
    pub(crate) reranker: String,
    #[serde(default = "default_candidates")]
    pub(crate) candidates: u64,
    #[serde(default = "default_rerank_text")]
    pub(crate) text: Vec<RerankText>,
    /// Overrides the reranker's `min_relevance` for this profile.
    #[serde(default)]
    pub(crate) min_relevance: Option<f64>,
}

/// A profile's `documents` stage.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DocumentsRaw {
    pub(crate) vector: String,
    #[serde(default = "default_document_candidates")]
    pub(crate) candidates: u64,
}

/// One `[models.NAME]`: an OpenAI-compatible chat endpoint and model.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) base_url: Option<Url>,
    pub(crate) model: ModelIdRaw,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
    /// Whether the model reads images.
    #[serde(default)]
    pub(crate) vision: bool,
    /// Sent as is; hosted reasoning models think by default.
    #[serde(default)]
    pub(crate) reasoning_effort: Option<String>,
    /// Chat requests in flight across all attachments.
    #[serde(default = "default_request_concurrency")]
    pub(crate) concurrency: usize,
    #[serde(default = "default_model_timeout_seconds")]
    pub(crate) timeout_seconds: u64,
    /// Sent as `max_tokens`; an answer that reaches it is dropped.
    #[serde(default = "default_max_output_tokens")]
    pub(crate) max_output_tokens: u64,
    /// Reporting only.
    #[serde(default)]
    pub(crate) price: Option<ModelPriceRaw>,
}

/// `[models.NAME].price`: US dollars per million tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelPriceRaw {
    #[serde(default)]
    pub(crate) input: Option<f64>,
    #[serde(default)]
    pub(crate) output: Option<f64>,
    /// Prompt tokens read from the provider's cache; default: the input price.
    #[serde(default)]
    pub(crate) cached: Option<f64>,
    /// Prompt tokens written to the provider's cache; default: the input price.
    #[serde(default)]
    pub(crate) cache_write: Option<f64>,
}

/// The `[enrichment]` namespace: one table per target. Its former flat keys (`model`,
/// `targets`, ...) are unknown fields.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichmentRaw {
    #[serde(default)]
    pub(crate) context: Option<EnrichmentTargetRaw>,
    #[serde(default)]
    pub(crate) equations: Option<EnrichmentTargetRaw>,
    #[serde(default)]
    pub(crate) figures: Option<EnrichmentTargetRaw>,
    #[serde(default)]
    pub(crate) tables: Option<EnrichmentTargetRaw>,
}

/// One `[enrichment.TARGET]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnrichmentTargetRaw {
    /// A `[models.NAME]` name.
    pub(crate) model: String,
    /// Characters of surrounding text; default 6,000 for `context`, 1,500 for the element targets.
    #[serde(default)]
    pub(crate) window_chars: Option<usize>,
    /// Characters of section text one context note covers; `context` only, default 3,200.
    #[serde(default)]
    pub(crate) region_chars: Option<usize>,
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

/// The `[qdrant]` namespace: the server; collections are named by `[indexes.NAME]`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QdrantRaw {
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) url: Option<Url>,
    /// The REST API, for the collection sizes `index status` reads from the telemetry.
    #[serde(default, deserialize_with = "optional_absolute_url")]
    pub(crate) rest_url: Option<Url>,
    #[serde(default)]
    pub(crate) api_key_env: Option<String>,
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

/// The `[tags]` namespace: the exclusion tag and the state tags written on items.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TagsRaw {
    #[serde(default = "default_exclude_tag")]
    pub(crate) exclude: String,
    #[serde(default)]
    pub(crate) states: bool,
    #[serde(default = "default_indexed_tag")]
    pub(crate) indexed: String,
    #[serde(default = "default_reindex_tag")]
    pub(crate) reindex: String,
    #[serde(default = "default_stale_metadata_tag")]
    pub(crate) stale_metadata: String,
    #[serde(default = "default_not_indexed_tag")]
    pub(crate) not_indexed: String,
    #[serde(default = "default_failed_tag")]
    pub(crate) failed: String,
}

impl Default for TagsRaw {
    fn default() -> Self {
        let config = crate::semantic::tags::TagsConfig::default();
        Self {
            exclude: config.exclude,
            states: config.states,
            indexed: config.names.indexed,
            reindex: config.names.reindex,
            stale_metadata: config.names.stale_metadata,
            not_indexed: config.names.not_indexed,
            failed: config.names.failed,
        }
    }
}

fn default_exclude_tag() -> String {
    TagsRaw::default().exclude
}
fn default_indexed_tag() -> String {
    TagsRaw::default().indexed
}
fn default_reindex_tag() -> String {
    TagsRaw::default().reindex
}
fn default_stale_metadata_tag() -> String {
    TagsRaw::default().stale_metadata
}
fn default_not_indexed_tag() -> String {
    TagsRaw::default().not_indexed
}
fn default_failed_tag() -> String {
    TagsRaw::default().failed
}

/// The `[usage]` namespace: how model usage is reported.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsageRaw {
    /// Whether `<cache_dir>/usage.jsonl` is written.
    #[serde(default = "default_usage_log")]
    pub(crate) log: bool,
}

impl Default for UsageRaw {
    fn default() -> Self {
        Self {
            log: default_usage_log(),
        }
    }
}

const fn default_usage_log() -> bool {
    true
}

// --- built-in Zotero defaults (lowest precedence) ---

pub(crate) fn default_library_type() -> LibraryType {
    LibraryType::Users
}

pub(crate) fn default_library_id() -> u64 {
    0
}

/// Candidates per prefetch branch and per rerank stage.
pub(crate) const DEFAULT_CANDIDATES: u64 = 50;

fn default_candidates() -> u64 {
    DEFAULT_CANDIDATES
}

fn default_document_candidates() -> u64 {
    10
}

fn default_rerank_text() -> Vec<RerankText> {
    vec![RerankText::Title, RerankText::Headings, RerankText::Text]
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

fn default_model_timeout_seconds() -> u64 {
    120
}

const fn default_max_output_tokens() -> u64 {
    4096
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

const fn default_parse_seconds_per_page() -> u64 {
    120
}

const fn default_parse_seconds_minimum() -> u64 {
    600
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
