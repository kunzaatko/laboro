//! Resolution of the named tables: `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[rerankers.*]`
//! and `[retrieval]` with its profiles. Every reference between them is checked here, so the
//! resolved [`Profiles`] only holds names that exist.

use std::collections::{BTreeMap, BTreeSet};

use super::grammar::{
    ChunkingOverrideRaw, ChunkingRaw, EmbeddingRaw, FusionRaw, IndexRaw, ProfileRaw, RerankerRaw, RetrievalRaw,
    VectorRaw, VectorTypeRaw,
};
use super::{ConfigError, MAX_CONCURRENCY, price, validate_chunking};
use crate::semantic::embedding::EmbeddingConfig;
use crate::semantic::profiles::{
    Bm25Config, Composition, ContextPart, DocumentsStage, ElementPart, IndexConfig, Level, NO_LANGUAGE, Prefetch,
    Profiles, RerankStage, RetrievalConfig, RetrievalProfile, SNOWBALL_LANGUAGES, VectorConfig, VectorKind,
    is_document_field,
};
use crate::semantic::qdrant::Fusion;
use crate::semantic::rerank::RerankerConfig;
use crate::semantic::usage::Prices;

const DEFAULT_EMBEDDING_BASE_URL: &str = "http://localhost:11434/v1";
/// Upper bound of every `candidates` key.
const MAX_CANDIDATES: u64 = 1000;
/// `fields` of a document vector when unset.
const DEFAULT_DOCUMENT_FIELDS: [&str; 2] = ["title", "abstractNote"];

/// The named tables of one configuration file.
pub(super) struct ProfilesRaw {
    pub(super) embeddings: BTreeMap<String, EmbeddingRaw>,
    pub(super) vectors: BTreeMap<String, VectorRaw>,
    pub(super) indexes: BTreeMap<String, IndexRaw>,
    pub(super) rerankers: BTreeMap<String, RerankerRaw>,
    pub(super) retrieval: Option<RetrievalRaw>,
}

fn invalid(message: impl Into<String>) -> ConfigError {
    ConfigError::InvalidCrossField {
        message: message.into(),
    }
}

/// Table names are lowercase letters, digits, `-` and `_`.
pub(super) fn check_name(namespace: &str, name: &str) -> Result<(), ConfigError> {
    let valid =
        !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if valid {
        Ok(())
    } else {
        Err(invalid(format!("[{namespace}.{name}]: names are lowercase letters, digits, `-` and `_`")))
    }
}

pub(super) fn resolve(raw: ProfilesRaw, chunking: &ChunkingRaw) -> Result<Profiles, ConfigError> {
    let embeddings = raw
        .embeddings
        .into_iter()
        .map(|(name, endpoint)| Ok((name.clone(), embedding(&name, endpoint)?)))
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let vectors = raw
        .vectors
        .into_iter()
        .map(|(name, vector_raw)| Ok((name.clone(), vector(&name, vector_raw, &embeddings)?)))
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let mut collections: BTreeMap<String, String> = BTreeMap::new();
    let mut indexes = BTreeMap::new();
    for (name, index_raw) in raw.indexes {
        let index = index(&name, index_raw, &vectors, chunking)?;
        if let Some(other) = collections.insert(index.collection.clone(), name.clone()) {
            return Err(invalid(format!(
                "indexes.{other} and indexes.{name} name the same collection {:?}; each index needs its own",
                index.collection
            )));
        }
        indexes.insert(name, index);
    }
    let rerankers = raw
        .rerankers
        .into_iter()
        .map(|(name, reranker_raw)| Ok((name.clone(), reranker(&name, reranker_raw)?)))
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let mut profiles = Profiles {
        embeddings,
        vectors,
        indexes,
        rerankers,
        retrieval: None,
    };
    profiles.retrieval = raw.retrieval.map(|retrieval_raw| retrieval(retrieval_raw, &profiles)).transpose()?;
    Ok(profiles)
}

fn embedding(name: &str, raw: EmbeddingRaw) -> Result<EmbeddingConfig, ConfigError> {
    check_name("embeddings", name)?;
    let key = |key: &str| format!("embeddings.{name}.{key}");
    let base_url = match raw.base_url {
        Some(url) => url,
        None => DEFAULT_EMBEDDING_BASE_URL.parse().map_err(|_| invalid("built-in embedding base_url is invalid"))?,
    };
    if !matches!(base_url.scheme(), "http" | "https") {
        return Err(invalid(format!("{} must be http(s)", key("base_url"))));
    }
    if raw.model.id.is_empty() {
        return Err(invalid(format!("{} must be non-empty", key("model"))));
    }
    if raw.model.cache_as.as_deref().is_some_and(str::is_empty) {
        return Err(invalid(format!("{} must be non-empty when set", key("model.cache_as"))));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(invalid(format!("{} must be non-empty when set", key("api_key_env"))));
    }
    if raw.dimensions == 0 {
        return Err(invalid(format!("{} must be a positive integer", key("dimensions"))));
    }
    if !(1..=2048).contains(&raw.batch_size) {
        return Err(invalid(format!("{} must be between 1 and 2048", key("batch_size"))));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(invalid(format!("{} must be between 1 and {MAX_CONCURRENCY}", key("concurrency"))));
    }
    for (name, value) in [
        ("max_image_pixels", raw.max_image_pixels),
        ("max_image_bytes", raw.max_image_bytes),
        ("max_input_tokens", raw.max_input_tokens),
    ] {
        if value == Some(0) {
            return Err(invalid(format!("{} must be a positive integer", key(name))));
        }
    }
    Ok(EmbeddingConfig {
        api: raw.api,
        base_url,
        model: raw.model.id,
        cache_as: raw.model.cache_as,
        api_key_env: raw.api_key_env,
        dimensions: raw.dimensions,
        batch_size: raw.batch_size,
        concurrency: raw.concurrency,
        query_prefix: raw.query_prefix,
        document_prefix: raw.document_prefix,
        image: raw.image,
        max_image_pixels: raw.max_image_pixels,
        max_image_bytes: raw.max_image_bytes,
        max_input_tokens: raw.max_input_tokens,
        prices: Prices {
            per_million_input_tokens: price(&key("price.input"), raw.price.unwrap_or_default().input)?,
            per_million_image_tokens: price(&key("price.image"), raw.price.unwrap_or_default().image)?,
            ..Prices::default()
        },
    })
}

/// A `type = "image"` vector: a figure's image through an endpoint that embeds images, with no
/// text keys.
fn image_vector(
    name: &str,
    raw: VectorRaw,
    embeddings: &BTreeMap<String, EmbeddingConfig>,
) -> Result<VectorConfig, ConfigError> {
    let key = |key: &str| format!("vectors.{name}.{key}");
    if raw.level != Level::Figure {
        return Err(invalid(format!(
            "{}: an image vector has level = \"figure\", found {:?}",
            key("level"),
            raw.level.as_str()
        )));
    }
    let text_keys = [
        (raw.blocks.is_some(), "blocks"),
        (raw.context.is_some(), "context"),
        (raw.parts.is_some(), "parts"),
        (raw.fields.is_some(), "fields"),
        (raw.language.is_some(), "language"),
        (raw.stopwords.is_some(), "stopwords"),
    ];
    if let Some((_, field)) = text_keys.iter().find(|(present, _)| *present) {
        return Err(invalid(format!("{} composes text; an image vector embeds the figure's image", key(field))));
    }
    let embedding = raw.embedding.ok_or_else(|| {
        invalid(format!("{} must name an [embeddings.NAME] endpoint for an image vector", key("embedding")))
    })?;
    let endpoint = embeddings.get(&embedding).ok_or_else(|| {
        invalid(format!("{} names {embedding:?}, which is not a defined [embeddings.NAME]", key("embedding")))
    })?;
    if !endpoint.image {
        return Err(invalid(format!(
            "vector {name:?} embeds images, but [embeddings.{embedding}] does not declare `image = true`"
        )));
    }
    Ok(VectorConfig {
        name: name.to_owned(),
        kind: VectorKind::Dense {
            embedding,
        },
        composition: Composition::Image {
            level: Level::Figure,
        },
    })
}

/// Sorts and checks a list of distinct, non-empty entries.
fn distinct<T: Ord + Clone>(key: &str, entries: &[T]) -> Result<Vec<T>, ConfigError> {
    let mut sorted = entries.to_vec();
    sorted.sort();
    if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid(format!("{key} must not repeat an entry")));
    }
    Ok(sorted)
}

fn vector(
    name: &str,
    raw: VectorRaw,
    embeddings: &BTreeMap<String, EmbeddingConfig>,
) -> Result<VectorConfig, ConfigError> {
    check_name("vectors", name)?;
    let key = |key: &str| format!("vectors.{name}.{key}");
    if raw.r#type == VectorTypeRaw::Image {
        return image_vector(name, raw, embeddings);
    }
    let level = raw.level.as_str();
    // Keys that only some levels take: `(present, key, levels that take it)`.
    let level_keys = [
        (raw.blocks.is_some(), "blocks", "chunk"),
        (raw.fields.is_some(), "fields", "document"),
        (raw.parts.is_some(), "parts", "equation, figure and table"),
        (raw.context.is_some() && raw.level == Level::Document, "context", "chunk and element"),
    ];
    let allowed = |key: &str| match raw.level {
        Level::Chunk => key == "blocks",
        Level::Document => key == "fields",
        Level::Equation | Level::Figure | Level::Table => key == "parts",
    };
    if let Some((_, field, levels)) =
        level_keys.iter().find(|(present, field, _)| *present && (*field == "context" || !allowed(field)))
    {
        return Err(invalid(format!(
            "{} is a key of {levels} vectors; this vector has level = \"{level}\"",
            key(field)
        )));
    }
    let context = distinct(&key("context"), raw.context.as_deref().unwrap_or_default())?;
    // Context lines each level can compose.
    let context_parts: &[ContextPart] = match raw.level {
        Level::Chunk => &[
            ContextPart::Title,
            ContextPart::Abstract,
            ContextPart::Headings,
            ContextPart::Enrichment,
            ContextPart::ElementDescriptions,
            ContextPart::References,
        ],
        Level::Document => &[],
        Level::Equation | Level::Figure | Level::Table => {
            &[ContextPart::Title, ContextPart::Abstract, ContextPart::Headings, ContextPart::Preceding]
        }
    };
    if let Some(part) = context.iter().find(|part| !context_parts.contains(part)) {
        return Err(invalid(format!(
            "{}: {:?} is not a context line of {level} vectors, which take {}",
            key("context"),
            part.as_str(),
            context_parts.iter().map(|part| part.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    let composition = match raw.level {
        Level::Chunk => {
            let blocks = match raw.blocks {
                Some(blocks) if blocks.is_empty() || blocks.iter().any(String::is_empty) => {
                    return Err(invalid(format!(
                        "{} must list one or more MinerU block types (omit it for every kept type)",
                        key("blocks")
                    )));
                }
                Some(blocks) => Some(distinct(&key("blocks"), &blocks)?),
                None => None,
            };
            Composition::Chunk {
                blocks,
                context,
            }
        }
        Level::Document => {
            let fields = match raw.fields {
                Some(fields) => fields,
                None => DEFAULT_DOCUMENT_FIELDS.iter().map(|field| (*field).to_owned()).collect(),
            };
            if fields.is_empty() {
                return Err(invalid(format!("{} must name one or more Zotero fields", key("fields"))));
            }
            if let Some(field) = fields.iter().find(|field| !is_document_field(field)) {
                return Err(invalid(format!(
                    "{}: {field:?} is not a Zotero field of the point payload (or `year`, `creators`, `tags`)",
                    key("fields")
                )));
            }
            distinct(&key("fields"), &fields)?;
            Composition::Document {
                fields,
            }
        }
        Level::Equation | Level::Figure | Level::Table => {
            let parts = raw.parts.unwrap_or_else(|| vec![ElementPart::Content, ElementPart::Description]);
            if parts.is_empty() {
                return Err(invalid(format!("{} must list content, description or both", key("parts"))));
            }
            distinct(&key("parts"), &parts)?;
            // LaTeX alone embeds poorly; keyword vectors may still index it.
            if raw.level == Level::Equation
                && raw.r#type == VectorTypeRaw::Dense
                && !parts.contains(&ElementPart::Description)
            {
                return Err(invalid(format!(
                    "{}: a dense equation vector must embed the description (add \"description\"); only a bm25 \
                     vector may index the LaTeX alone",
                    key("parts")
                )));
            }
            Composition::Element {
                level: raw.level,
                parts,
                context,
            }
        }
    };
    let kind = match raw.r#type {
        // Image vectors were resolved by `image_vector` above.
        VectorTypeRaw::Dense | VectorTypeRaw::Image => {
            for (present, field) in [(raw.language.is_some(), "language"), (raw.stopwords.is_some(), "stopwords")] {
                if present {
                    return Err(invalid(format!("{} is a bm25 key; this vector has type = \"dense\"", key(field))));
                }
            }
            let embedding = raw.embedding.ok_or_else(|| {
                invalid(format!("{} must name an [embeddings.NAME] endpoint for a dense vector", key("embedding")))
            })?;
            if !embeddings.contains_key(&embedding) {
                return Err(invalid(format!(
                    "{} names {embedding:?}, which is not a defined [embeddings.NAME]",
                    key("embedding")
                )));
            }
            VectorKind::Dense {
                embedding,
            }
        }
        VectorTypeRaw::Bm25 => {
            if raw.embedding.is_some() {
                return Err(invalid(format!(
                    "{}: a bm25 vector is computed by Qdrant and names no endpoint",
                    key("embedding")
                )));
            }
            let defaults = Bm25Config::default();
            let language = raw.language.unwrap_or(defaults.language);
            if language != NO_LANGUAGE && !SNOWBALL_LANGUAGES.contains(&language.as_str()) {
                return Err(invalid(format!(
                    "{} must be \"{NO_LANGUAGE}\" or a lowercase Snowball language ({}), found {language:?}",
                    key("language"),
                    SNOWBALL_LANGUAGES.join(", ")
                )));
            }
            let stopwords = match raw.stopwords {
                Some(words) => {
                    if let Some(word) = words
                        .iter()
                        .find(|word| word.is_empty() || word.chars().any(|c| c.is_whitespace() || c.is_uppercase()))
                    {
                        return Err(invalid(format!(
                            "{} entries must be non-empty lowercase single tokens, found {word:?}",
                            key("stopwords")
                        )));
                    }
                    let mut words = words;
                    words.sort();
                    words.dedup();
                    words
                }
                None => defaults.stopwords,
            };
            VectorKind::Bm25(Bm25Config {
                language,
                stopwords,
            })
        }
    };
    Ok(VectorConfig {
        name: name.to_owned(),
        kind,
        composition,
    })
}

fn index(
    name: &str,
    raw: IndexRaw,
    vectors: &BTreeMap<String, VectorConfig>,
    chunking: &ChunkingRaw,
) -> Result<IndexConfig, ConfigError> {
    check_name("indexes", name)?;
    if raw.collection.is_empty() {
        return Err(invalid(format!("indexes.{name}.collection must be non-empty")));
    }
    if raw.vectors.is_empty() {
        return Err(invalid(format!("indexes.{name}.vectors must name one or more [vectors.NAME]")));
    }
    distinct(&format!("indexes.{name}.vectors"), &raw.vectors)?;
    if let Some(missing) = raw.vectors.iter().find(|vector| !vectors.contains_key(*vector)) {
        return Err(invalid(format!(
            "indexes.{name}.vectors names {missing:?}, which is not a defined [vectors.NAME]"
        )));
    }
    let chunking =
        validate_chunking(merged(chunking, raw.chunking.unwrap_or_default())).map_err(|error| match error {
            ConfigError::InvalidCrossField {
                message,
            } => invalid(format!("indexes.{name}: {message}")),
            other => other,
        })?;
    Ok(IndexConfig {
        name: name.to_owned(),
        collection: raw.collection,
        vectors: raw.vectors,
        chunking,
    })
}

/// `[chunking]` with an index's overrides applied.
fn merged(base: &ChunkingRaw, overrides: ChunkingOverrideRaw) -> ChunkingRaw {
    ChunkingRaw {
        drop: overrides.drop.unwrap_or_else(|| base.drop.clone()),
        bibliography: overrides.bibliography.unwrap_or(base.bibliography),
        target_chars: overrides.target_chars.unwrap_or(base.target_chars),
        max_chars: overrides.max_chars.unwrap_or(base.max_chars),
        min_chars: overrides.min_chars.unwrap_or(base.min_chars),
    }
}

fn reranker(name: &str, raw: RerankerRaw) -> Result<RerankerConfig, ConfigError> {
    check_name("rerankers", name)?;
    let key = |key: &str| format!("rerankers.{name}.{key}");
    if !matches!(raw.base_url.scheme(), "http" | "https") {
        return Err(invalid(format!("{} must be http(s)", key("base_url"))));
    }
    if raw.model.id.is_empty() {
        return Err(invalid(format!("{} must be non-empty", key("model"))));
    }
    if raw.model.cache_as.is_some() {
        return Err(invalid(format!("{} has no effect: rerank results are not cached", key("model.cache_as"))));
    }
    if raw.api_key_env.as_deref().is_some_and(str::is_empty) {
        return Err(invalid(format!("{} must be non-empty when set", key("api_key_env"))));
    }
    if !(1..=MAX_CONCURRENCY).contains(&raw.concurrency) {
        return Err(invalid(format!("{} must be between 1 and {MAX_CONCURRENCY}", key("concurrency"))));
    }
    Ok(RerankerConfig {
        api: raw.api,
        base_url: raw.base_url,
        model: raw.model.id,
        api_key_env: raw.api_key_env,
        concurrency: raw.concurrency,
        prices: {
            let prices = raw.price.unwrap_or_default();
            Prices {
                per_million_input_tokens: price(&key("price.input"), prices.input)?,
                per_thousand_searches: price(&key("price.searches"), prices.searches)?,
                ..Prices::default()
            }
        },
        min_relevance: min_relevance(&key("min_relevance"), raw.min_relevance)?,
    })
}

/// Checks a relevance threshold: any finite number, since some rerankers return logits.
fn min_relevance(key: &str, value: Option<f64>) -> Result<Option<f32>, ConfigError> {
    value
        .map(|threshold| {
            let threshold = threshold as f32;
            if threshold.is_finite() {
                Ok(threshold)
            } else {
                Err(invalid(format!("{key} must be a finite number")))
            }
        })
        .transpose()
}

fn candidates(key: &str, value: u64) -> Result<u64, ConfigError> {
    if (1..=MAX_CANDIDATES).contains(&value) {
        Ok(value)
    } else {
        Err(invalid(format!("{key} must be between 1 and {MAX_CANDIDATES}")))
    }
}

/// Checks RRF weights: one positive finite number per prefetch.
fn rrf_weights(key: &str, weights: &[f64], prefetches: usize) -> Result<Vec<f32>, ConfigError> {
    if weights.len() != prefetches {
        return Err(invalid(format!(
            "{key} must hold one weight per prefetch ({prefetches}), found {}",
            weights.len()
        )));
    }
    weights
        .iter()
        .map(|weight| {
            let weight = *weight as f32;
            if weight.is_finite() && weight > 0.0 {
                Ok(weight)
            } else {
                Err(invalid(format!("{key} must hold positive finite numbers")))
            }
        })
        .collect()
}

fn retrieval(raw: RetrievalRaw, profiles: &Profiles) -> Result<RetrievalConfig, ConfigError> {
    if raw.profiles.is_empty() {
        return Err(invalid("[retrieval] needs one or more [retrieval.NAME] profiles"));
    }
    let resolved = raw
        .profiles
        .into_iter()
        .map(|(name, profile_raw)| Ok((name.clone(), profile(&name, profile_raw, profiles)?)))
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let default = raw.default.ok_or_else(|| invalid("retrieval.default must name the default profile"))?;
    if !resolved.contains_key(&default) {
        return Err(invalid(format!(
            "retrieval.default names {default:?}, which is not a [retrieval.NAME] profile ({})",
            resolved.keys().cloned().collect::<Vec<_>>().join(", ")
        )));
    }
    Ok(RetrievalConfig {
        default,
        profiles: resolved,
    })
}

fn profile(name: &str, raw: ProfileRaw, profiles: &Profiles) -> Result<RetrievalProfile, ConfigError> {
    check_name("retrieval", name)?;
    let key = |key: &str| format!("retrieval.{name}.{key}");
    if raw.description.trim().is_empty() {
        return Err(invalid(format!("{} must say when to use the profile", key("description"))));
    }
    let index = profiles.indexes.get(&raw.index).ok_or_else(|| {
        invalid(format!("{} names {:?}, which is not a defined [indexes.NAME]", key("index"), raw.index))
    })?;
    // A vector of the index, by name.
    let vector_of = |key: &str, vector: &str| -> Result<&VectorConfig, ConfigError> {
        if !index.vectors.iter().any(|name| name == vector) {
            return Err(invalid(format!("{key}: index {:?} has no vector {vector:?}", index.name)));
        }
        profiles.vectors.get(vector).ok_or_else(|| invalid(format!("{key}: {vector:?} is not a defined vector")))
    };
    if raw.prefetch.is_empty() {
        return Err(invalid(format!("{} must list one or more {{ vector, candidates }} entries", key("prefetch"))));
    }
    let prefetch = raw
        .prefetch
        .iter()
        .map(|entry| {
            let vector = vector_of(&key("prefetch"), &entry.vector)?;
            Ok(Prefetch {
                vector: entry.vector.clone(),
                candidates: candidates(&key("prefetch.candidates"), entry.candidates)?,
                level: vector.level(),
            })
        })
        .collect::<Result<Vec<_>, ConfigError>>()?;
    let fusion = match (raw.fusion, raw.rrf_k, prefetch.len()) {
        (None, Some(_), _) | (Some(FusionRaw::Dbsf), Some(_), _) => {
            return Err(invalid(format!("{} is only valid with fusion = \"rrf\"", key("rrf_k"))));
        }
        (_, Some(0), _) => return Err(invalid(format!("{} must be at least 1", key("rrf_k")))),
        (None, None, 1) => None,
        (None, None, _) => {
            return Err(invalid(format!(
                "{} (\"rrf\" or \"dbsf\") is required with several prefetches",
                key("fusion")
            )));
        }
        (Some(_), _, 1) => {
            return Err(invalid(format!("{} needs several prefetches; this profile has one", key("fusion"))));
        }
        (Some(FusionRaw::Rrf), k, _) => Some(Fusion::Rrf {
            k,
            weights: Vec::new(),
        }),
        (Some(FusionRaw::Dbsf), None, _) => Some(Fusion::Dbsf),
    };
    let fusion = match (fusion, raw.rrf_weights) {
        (fusion, None) => fusion,
        (
            Some(Fusion::Rrf {
                k,
                ..
            }),
            Some(weights),
        ) => Some(Fusion::Rrf {
            k,
            weights: rrf_weights(&key("rrf_weights"), &weights, prefetch.len())?,
        }),
        (_, Some(_)) => {
            return Err(invalid(format!(
                "{} is only valid with fusion = \"rrf\" and several prefetches",
                key("rrf_weights")
            )));
        }
    };
    let rerank = raw
        .rerank
        .map(|stage| {
            if !profiles.rerankers.contains_key(&stage.reranker) {
                return Err(invalid(format!(
                    "{} names {:?}, which is not a defined [rerankers.NAME]",
                    key("rerank.reranker"),
                    stage.reranker
                )));
            }
            if stage.text.is_empty() {
                return Err(invalid(format!(
                    "{} must list one or more of title, abstract, headings, text",
                    key("rerank.text")
                )));
            }
            let default = profiles.rerankers.get(&stage.reranker).and_then(|reranker| reranker.min_relevance);
            Ok(RerankStage {
                candidates: candidates(&key("rerank.candidates"), stage.candidates)?,
                text: distinct(&key("rerank.text"), &stage.text)?,
                min_relevance: min_relevance(&key("rerank.min_relevance"), stage.min_relevance)?.or(default),
                reranker: stage.reranker,
            })
        })
        .transpose()?;
    let documents = raw
        .documents
        .map(|stage| {
            let vector = vector_of(&key("documents"), &stage.vector)?;
            if vector.level() != Level::Document {
                return Err(invalid(format!(
                    "{}: vector {:?} has level = \"{}\"; the documents stage needs a document-level vector",
                    key("documents"),
                    stage.vector,
                    vector.level().as_str()
                )));
            }
            Ok(DocumentsStage {
                vector: stage.vector,
                candidates: candidates(&key("documents.candidates"), stage.candidates)?,
            })
        })
        .transpose()?;
    let levels: BTreeSet<Level> = prefetch.iter().map(|branch| branch.level).collect();
    if documents.is_some() && !levels.iter().any(|level| level.is_attachment()) {
        return Err(invalid(format!(
            "{}: the documents stage restricts passage prefetches (chunk or element), and this profile has none",
            key("documents")
        )));
    }
    Ok(RetrievalProfile {
        name: name.to_owned(),
        description: raw.description.trim().to_owned(),
        index: raw.index,
        prefetch,
        fusion,
        rerank,
        documents,
    })
}
