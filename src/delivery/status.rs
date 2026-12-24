//! `index status`: a read-only report of the configuration, Qdrant, library coverage and caches.
//!
//! Status never contacts MinerU or an embedding endpoint, never writes and takes no lock. On a
//! terminal, a spinner names the step it is on while it collects. Each
//! section is gathered on its own: a failing service fills its section with the error (naming the
//! configured URL) and the report goes on. Coverage classifies the listing with the same planner
//! as `index sync --dry-run`, per index. Index cost sums what each index's points record in
//! `index.usage` and estimates what indexing the rest of the scope would cost, by pages.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::output::{ConfigSummary, Stream, approx, changed, key_values, title};
use crate::config::ResolvedConfig;
use crate::format;
use crate::semantic::cache::{MineruCache, Usage};
use crate::semantic::embedding_cache::EmbeddingCache;
use crate::semantic::enrich;
use crate::semantic::extract::{ExtractPlan, ExtractService, SelectorUnion, TargetRow, TargetStatus};
use crate::semantic::profiles::{IndexConfig, Level, Profiles, VectorKind};
use crate::semantic::progress::{Change, Progress, Step};
use crate::semantic::qdrant::{self, CollectionSize, CollectionStatus, QdrantStore};
use crate::semantic::sync::{self, Coverage};
use crate::semantic::tags::ItemStates;
use crate::semantic::usage::{Key, Kind, PriceBook, Recorded, Tally};
use crate::text::safe_text;

/// One section: its facts, or the error that prevented gathering them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Section<T> {
    Ok(T),
    Error {
        error: String,
    },
}

impl<T> Section<T> {
    fn error(error: impl std::fmt::Display) -> Self {
        Self::Error {
            error: safe_text(&error.to_string()),
        }
    }

    fn ok(&self) -> Option<&T> {
        match self {
            Self::Ok(value) => Some(value),
            Self::Error {
                ..
            } => None,
        }
    }
}

/// The selectors the report covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Scope {
    pub(crate) all: bool,
    pub(crate) collections: Vec<String>,
    pub(crate) items: Vec<String>,
}

/// What the Zotero listing of the scope holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct Listing {
    /// Inspected PDF attachments: the targets sync classifies.
    pub(crate) pdf_attachments: usize,
    /// Attachments that are not indexable PDFs or whose file is unavailable.
    pub(crate) skipped: usize,
    /// Failed attachment listings or item lookups.
    pub(crate) failed: usize,
}

impl Listing {
    /// Counts the rows the way sync does: rows without a key failed, rows without an inspected
    /// target are skipped.
    fn of(plan: &ExtractPlan) -> Self {
        let failed = plan.rows.iter().filter(|row| row.attachment_key.is_empty()).count();
        let pdf_attachments = plan.rows.iter().filter(|row| row.prepared.is_some()).count();
        Self {
            pdf_attachments,
            skipped: plan.rows.len() - failed - pdf_attachments,
            failed,
        }
    }
}

/// A cache directory's entries and size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CacheSection {
    pub(crate) directory: String,
    #[serde(flatten)]
    pub(crate) usage: Usage,
}

/// The Qdrant server and the collection of each reported index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct QdrantStatus {
    pub(crate) server_version: String,
    /// The web UI the server serves on its REST port.
    pub(crate) dashboard: String,
    /// By index name.
    pub(crate) indexes: BTreeMap<String, IndexCollection>,
    /// Why the sizes are unknown: the telemetry request failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) telemetry_error: Option<String>,
}

/// One index's collection: its layout compared with the configuration, and its storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct IndexCollection {
    #[serde(flatten)]
    pub(crate) status: CollectionStatus,
    /// From Qdrant's REST telemetry; absent when it did not report the collection.
    pub(crate) size: Option<CollectionSize>,
}

/// The whole report; `--json` prints it as is.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct StatusReport {
    pub(crate) configuration: ConfigSummary,
    pub(crate) scope: Scope,
    pub(crate) qdrant: Section<QdrantStatus>,
    pub(crate) zotero: Section<Listing>,
    /// By index name.
    pub(crate) coverage: Section<BTreeMap<String, Coverage>>,
    pub(crate) index_cost: Section<IndexCosts>,
    pub(crate) mineru_cache: Section<CacheSection>,
    pub(crate) enrichment_cache: Section<CacheSection>,
    pub(crate) embedding_cache: Section<CacheSection>,
    pub(crate) translator_cache: Section<CacheSection>,
    /// Items whose state tags `--tag` changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) state_tags: Option<usize>,
}

/// What each index cost to make and what the rest of the scope would cost.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct IndexCosts {
    /// By index name.
    pub(crate) indexes: BTreeMap<String, IndexCost>,
}

/// One index's recorded usage and the estimate for the PDFs in scope it does not cover.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct IndexCost {
    /// PDF attachments whose points record usage, and the pages they span.
    pub(crate) attachments: usize,
    pub(crate) pages: u64,
    /// Points written before usage was recorded; not counted.
    pub(crate) points_without_usage: u64,
    /// Dense vectors, by name.
    pub(crate) vectors: BTreeMap<String, VectorCost>,
    /// Enrichment targets, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) enrichment: BTreeMap<String, EnrichmentCost>,
    /// What the recorded usage cost; null when a price or a count is missing.
    pub(crate) cost: Option<f64>,
    pub(crate) estimate: ScopeEstimate,
}

/// What is left to index in scope.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ScopeEstimate {
    /// PDF attachments not indexed or due for re-indexing, and their pages.
    pub(crate) pdf_attachments: usize,
    pub(crate) pages: u64,
    /// Some page counts are estimated from file sizes.
    pub(crate) pages_estimated: bool,
    /// Of `pages`: those of PDFs whose cached MinerU result was checked against the caches; the
    /// estimates count their uncached requests and texts instead of their pages.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) checked_pages: u64,
    /// Document points to write.
    pub(crate) documents: usize,
    /// The sum of the estimates' costs; null when one is unavailable.
    pub(crate) cost: Option<f64>,
}

/// One dense vector's recorded usage and estimate.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct VectorCost {
    pub(crate) level: Level,
    pub(crate) endpoint: String,
    pub(crate) model: String,
    /// Points that record the vector's usage.
    pub(crate) points: u64,
    /// Text or, for an image vector, image tokens; null when no point records them.
    pub(crate) tokens: Option<u64>,
    /// An image vector: its tokens are image tokens.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) image: bool,
    pub(crate) cost: Option<f64>,
    /// Chunk vectors: tokens per page of the recorded attachments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tokens_per_page: Option<f64>,
    /// Document vectors: tokens per document point.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tokens_per_document: Option<f64>,
    /// Null without a rate (nothing recorded yet).
    pub(crate) estimate: Option<Estimate>,
}

/// The recorded usage and estimate of one enrichment target.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct EnrichmentCost {
    /// The `[models.NAME]` name.
    pub(crate) endpoint: String,
    pub(crate) model: String,
    /// Chunk points that record enrichment usage.
    pub(crate) points: u64,
    pub(crate) input_tokens: Option<u64>,
    /// Of `input_tokens`: read from the provider's prompt cache; absent when none were.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) cached_input_tokens: u64,
    /// Of `input_tokens`: written to the provider's prompt cache; absent when none were.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) cache_write_tokens: u64,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) cost: Option<f64>,
    pub(crate) input_tokens_per_page: Option<f64>,
    pub(crate) output_tokens_per_page: Option<f64>,
    pub(crate) estimate: Option<EnrichmentEstimate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Estimate {
    /// Null when the provider reported only costs.
    pub(crate) tokens: Option<u64>,
    /// Null when the recorded usage has no cost.
    pub(crate) cost: Option<f64>,
    /// Texts of the checked PDFs without cached values.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) texts: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct EnrichmentEstimate {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cost: Option<f64>,
    /// Requests of the checked PDFs without a cached answer.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) requests: u64,
}

const fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// What is left to embed in one index: from the classification, the page counts and, for the PDFs
/// whose MinerU result is cached, what the caches lack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Remaining {
    pub(crate) pdf_attachments: usize,
    pub(crate) pages: u64,
    pub(crate) pages_estimated: bool,
    pub(crate) documents: usize,
    /// Of `pages`: those of the PDFs checked against the caches.
    pub(crate) checked_pages: u64,
    /// For the checked PDFs: per enrichment target, the requests without a cached answer.
    pub(crate) enrichment_requests: BTreeMap<String, u64>,
    /// For the checked PDFs: per dense vector, the texts without cached values.
    pub(crate) vector_texts: BTreeMap<String, u64>,
}

/// Scales `amount` (spent on `basis` units) to `units`.
fn scale(amount: f64, basis: u64, units: u64) -> Option<f64> {
    (basis > 0).then_some(amount * units as f64 / basis as f64)
}

/// [`scale`], but nothing for no units.
fn part(amount: f64, basis: u64, units: u64) -> Option<f64> {
    if units == 0 {
        Some(0.0)
    } else {
        scale(amount, basis, units)
    }
}

/// Known token counts of recorded shares: absent when no share records them.
fn known_tokens(tally: &Tally) -> Option<u64> {
    let total = tally.total();
    (total.requests > total.unreported).then_some(total.input_tokens + total.image_tokens)
}

/// An index's cost from its recorded usage, the configured prices and what is left to embed.
/// Pure: status reads the collection and counts the pages.
pub(crate) fn index_cost(
    profiles: &Profiles,
    index: &IndexConfig,
    enrichment: Option<&enrich::EnrichmentConfig>,
    recorded: &Recorded,
    remaining: &Remaining,
    prices: &PriceBook,
) -> IndexCost {
    let pages = recorded.total_pages();
    // A part without recorded usage costs nothing in an empty index, and an unknown amount in one
    // whose points record other usage.
    let empty = recorded.pages.is_empty() && recorded.documents == 0;
    let part_cost = |points: u64, key: &Key, tally: &Tally| {
        if points > 0 {
            prices.cost(key, tally)
        } else {
            empty.then_some(0.0)
        }
    };
    let mut vectors = BTreeMap::new();
    for vector in profiles.vectors_of(index) {
        let (
            VectorKind::Dense {
                embedding,
            },
            Some(endpoint),
        ) = (&vector.kind, profiles.endpoint(vector))
        else {
            continue;
        };
        let level = vector.level();
        let source = if level.is_attachment() {
            &recorded.chunk_vectors
        } else {
            &recorded.document_vectors
        };
        let tally = source.get(&vector.name).copied().unwrap_or_default();
        let key = Key {
            kind: Kind::Embedding,
            endpoint: embedding.clone(),
            model: endpoint.model.clone(),
            ..Key::default()
        };
        let points = tally.total().requests;
        let tokens = known_tokens(&tally);
        let cost = part_cost(points, &key, &tally);
        // Unchecked PDFs by their pages; checked ones by their uncached texts, at the rate per point.
        let (basis, units, texts) = if level.is_attachment() {
            let texts = remaining.vector_texts.get(&vector.name).copied().unwrap_or_default();
            (pages, remaining.pages.saturating_sub(remaining.checked_pages), texts)
        } else {
            (recorded.documents, remaining.documents as u64, 0)
        };
        let share = |amount: f64| Some(part(amount, basis, units)? + part(amount, points, texts)?);
        let rate = tokens.and_then(|tokens| scale(tokens as f64, basis, 1));
        // From the tokens, or from the costs alone when the provider reported no tokens.
        let estimate = (tokens.is_some() || points > 0 && cost.is_some())
            .then(|| Estimate {
                tokens: tokens.and_then(|tokens| share(tokens as f64)).map(|tokens| tokens.round() as u64),
                cost: cost.and_then(share),
                texts,
            })
            .filter(|estimate| estimate.tokens.is_some() || estimate.cost.is_some());
        vectors.insert(
            vector.name.clone(),
            VectorCost {
                level,
                endpoint: embedding.clone(),
                model: endpoint.model.clone(),
                points,
                tokens,
                image: vector.is_image(),
                cost,
                tokens_per_page: rate.filter(|_| level.is_attachment()),
                tokens_per_document: rate.filter(|_| level == Level::Document),
                estimate,
            },
        );
    }
    let targets = enrichment.map(|config| &config.targets).into_iter().flatten();
    let enrichment: BTreeMap<String, EnrichmentCost> = targets
        .map(|(target, config)| {
            let model = &config.model.model;
            let tally = recorded.enrichment.get(target.as_str()).copied().unwrap_or_default();
            let key = Key {
                kind: Kind::Enrichment,
                endpoint: config.model.name.clone(),
                model: model.clone(),
                ..Key::default()
            };
            let total = tally.total();
            let points = total.requests;
            let known = points > total.unreported;
            let cost = part_cost(points, &key, &tally);
            let input_rate = known.then(|| scale(total.input_tokens as f64, pages, 1)).flatten();
            let output_rate = known.then(|| scale(total.output_tokens as f64, pages, 1)).flatten();
            // Unchecked PDFs by their pages; checked ones by their uncached requests.
            let unchecked = remaining.pages.saturating_sub(remaining.checked_pages);
            let requests = remaining.enrichment_requests.get(target.as_str()).copied().unwrap_or_default();
            let share = |amount: f64| Some(part(amount, pages, unchecked)? + part(amount, points, requests)?);
            let cost = EnrichmentCost {
                endpoint: config.model.name.clone(),
                model: model.clone(),
                points,
                input_tokens: known.then_some(total.input_tokens),
                cached_input_tokens: total.cached_input_tokens,
                cache_write_tokens: total.cache_write_tokens,
                output_tokens: known.then_some(total.output_tokens),
                cost,
                input_tokens_per_page: input_rate,
                output_tokens_per_page: output_rate,
                estimate: known
                    .then(|| {
                        Some(EnrichmentEstimate {
                            input_tokens: share(total.input_tokens as f64)?.round() as u64,
                            output_tokens: share(total.output_tokens as f64)?.round() as u64,
                            cost: cost.and_then(share),
                            requests,
                        })
                    })
                    .flatten(),
            };
            (target.as_str().to_owned(), cost)
        })
        .collect();
    let costs = vectors.values().map(|vector| vector.cost).chain(enrichment.values().map(|enrichment| enrichment.cost));
    let estimates = vectors
        .values()
        .map(|vector| {
            let needed = if vector.level.is_attachment() {
                remaining.pages > 0
            } else {
                remaining.documents > 0
            };
            if needed {
                vector.estimate.and_then(|estimate| estimate.cost)
            } else {
                Some(0.0)
            }
        })
        .chain(enrichment.values().map(|enrichment| {
            if remaining.pages > 0 {
                enrichment.estimate.and_then(|estimate| estimate.cost)
            } else {
                Some(0.0)
            }
        }));
    IndexCost {
        attachments: recorded.pages.len(),
        pages,
        points_without_usage: recorded.unrecorded,
        cost: costs.sum(),
        estimate: ScopeEstimate {
            pdf_attachments: remaining.pdf_attachments,
            pages: remaining.pages,
            pages_estimated: remaining.pages_estimated,
            checked_pages: remaining.checked_pages,
            documents: remaining.documents,
            cost: estimates.sum(),
        },
        vectors,
        enrichment,
    }
}

/// Gathers every section for the indexes named in `index_names` (all when empty), naming each step
/// through `progress`. Failures end up in their section, never in the result.
pub(crate) async fn gather(
    file: Option<&Path>,
    resolved: &ResolvedConfig,
    selectors: &SelectorUnion,
    index_names: &[String],
    tag: bool,
    progress: &dyn Progress,
) -> StatusReport {
    let indexes = resolved.indexes(index_names);
    let qdrant_config = resolved.qdrant();
    let qdrant_url = qdrant_config.url.origin().ascii_serialization();
    // Request errors already name the server; others get its URL.
    let in_qdrant = |error: &dyn std::fmt::Display| {
        let message = error.to_string();
        if message.contains(&qdrant_url) {
            message
        } else {
            format!("Qdrant at {qdrant_url}: {message}")
        }
    };
    let store = resolved
        .qdrant_api_key()
        .map_err(anyhow::Error::from)
        .and_then(|key| Ok(QdrantStore::new(&qdrant_config, "", key)?))
        .map_err(|error| in_qdrant(&format!("{error:#}")));
    progress.step(Step::ConnectingQdrant);
    let qdrant = match (&store, &indexes) {
        (_, Err(error)) => Section::error(error),
        (Err(error), _) => Section::error(error),
        (Ok(store), Ok(indexes)) => match qdrant_status(resolved, store, indexes).await {
            Ok(status) => Section::Ok(status),
            Err(error) => Section::error(in_qdrant(&format!("{error:#}"))),
        },
    };

    let zotero_url = resolved.zotero_capability_value(None).local_base_url;
    progress.step(Step::ConnectingZotero);
    let service = super::cli::extract_service(resolved, false).await;
    let plan = match &service {
        Ok(service) => service.plan(selectors, progress).await.map_err(anyhow::Error::from),
        Err(error) => Err(anyhow::anyhow!("{error:#}")),
    }
    .map_err(|error| format!("Zotero at {zotero_url}: {error:#}"));
    let zotero = match &plan {
        Ok(plan) => Section::Ok(Listing::of(plan)),
        Err(error) => Section::error(error),
    };
    let mut state_tags = None;
    let (coverage, index_cost) = match (&plan, &store, qdrant.ok(), &indexes, &service) {
        (Err(_), ..) | (.., Err(_)) => {
            let error = "needs the Zotero listing (see the zotero section)";
            (Section::error(error), Section::error(error))
        }
        (_, Err(_), ..) | (_, _, None, ..) | (_, _, _, Err(_), _) => {
            let error = "needs Qdrant (see the qdrant section)";
            (Section::error(error), Section::error(error))
        }
        (Ok(plan), Ok(store), Some(_), Ok(indexes), Ok(service)) => {
            match coverage(resolved, service, plan, store, indexes, selectors, progress).await {
                Ok((coverage, costs, items)) => {
                    if tag {
                        let names = &resolved.tags().names;
                        state_tags = Some(
                            sync::write_state_tags(service.source(), plan, &items, names, indexes, progress).await,
                        );
                    }
                    (Section::Ok(coverage), costs)
                }
                Err(error) => {
                    let error = format!("{error:#}");
                    (Section::error(&error), Section::error(error))
                }
            }
        }
    };

    progress.step(Step::ScanningCaches);
    let cache_dir = resolved.storage().cache_dir.clone();
    let mineru_cache = cache_section(cache_dir.join("mineru"), {
        let cache = MineruCache::new(&cache_dir);
        move || cache.usage()
    })
    .await;
    let enrichment_cache = cache_section(cache_dir.join("enrichment"), {
        let cache_dir = cache_dir.clone();
        move || enrich::cache_usage(&cache_dir)
    })
    .await;
    let embeddings = EmbeddingCache::new(&cache_dir);
    let embedding_cache = cache_section(embeddings.directory().to_path_buf(), move || embeddings.usage()).await;
    let translator_dir = crate::zotero::translation::cache::directory(&cache_dir);
    let translator_cache =
        cache_section(translator_dir.clone(), move || crate::semantic::cache::directory_usage(&translator_dir, "json"))
            .await;

    StatusReport {
        configuration: ConfigSummary::new(
            file,
            resolved,
            resolved.retrieval().map(|retrieval| retrieval.profiles.keys().cloned().collect()).unwrap_or_default(),
        ),
        scope: Scope {
            all: selectors.all,
            collections: selectors.collections.clone(),
            items: selectors.items.clone(),
        },
        qdrant,
        zotero,
        coverage,
        index_cost,
        mineru_cache,
        enrichment_cache,
        embedding_cache,
        translator_cache,
        state_tags,
    }
}

/// The server version, each index's collection compared with its configured vectors, and the
/// collections' sizes from the REST telemetry, which may fail on its own.
async fn qdrant_status(
    resolved: &ResolvedConfig,
    store: &QdrantStore,
    indexes: &[IndexConfig],
) -> anyhow::Result<QdrantStatus> {
    let server_version = store.server_version().await?;
    let mut statuses = Vec::new();
    for index in indexes {
        let desired = sync::vector_schema(resolved.profiles(), index);
        let status = store.for_collection(&index.collection).collection_status(&desired).await?;
        statuses.push((index.name.clone(), status));
    }
    let sizes = match resolved.qdrant_api_key() {
        Ok(key) => qdrant::collection_sizes(&resolved.qdrant(), key.as_ref()).await.map_err(anyhow::Error::from),
        Err(error) => Err(error.into()),
    };
    let (sizes, telemetry_error) = match sizes {
        Ok(sizes) => (sizes, None),
        Err(error) => (BTreeMap::new(), Some(safe_text(&format!("{error:#}")))),
    };
    let rest = resolved.qdrant().rest_url;
    Ok(QdrantStatus {
        server_version,
        dashboard: rest.join("dashboard").map_or_else(|_| rest.to_string(), String::from),
        indexes: statuses
            .into_iter()
            .map(|(name, status)| {
                let size = sizes.get(&status.collection).copied();
                (
                    name,
                    IndexCollection {
                        status,
                        size,
                    },
                )
            })
            .collect(),
        telemetry_error,
    })
}

/// Classifies the listing against each index's collection like a dry run, with the deletion guard
/// lifted so that every indexed attachment and item missing from the library is counted; then
/// reads what each index's points record in `index.usage` and counts the pages left to embed.
async fn coverage(
    resolved: &ResolvedConfig,
    service: &ExtractService,
    plan: &ExtractPlan,
    store: &QdrantStore,
    indexes: &[IndexConfig],
    selectors: &SelectorUnion,
    progress: &dyn Progress,
) -> anyhow::Result<(BTreeMap<String, Coverage>, Section<IndexCosts>, ItemStates)> {
    progress.step(Step::ReadingCollection);
    let mut states = Vec::with_capacity(indexes.len());
    for index in indexes {
        states.push(sync::index_state(&store.for_collection(&index.collection)).await?);
    }
    let (mineru, enrichment) = (resolved.mineru(), resolved.enrichment());
    let settings = sync::Settings {
        library: resolved.library_identity(),
        mineru: &mineru,
        enrichment: enrichment.as_ref(),
        profiles: resolved.profiles(),
        indexes,
        tags: resolved.tags(),
    };
    let classification = sync::classify_targets(plan, &states, &settings, selectors.all, true, true);
    let coverage: BTreeMap<String, Coverage> = indexes
        .iter()
        .enumerate()
        .map(|(position, index)| (index.name.clone(), classification.coverage(position)))
        .collect();
    let items = classification.item_states(plan, &states, &settings);

    // Page counts of every target some index would embed, counted once.
    let to_embed: Vec<Vec<&TargetRow>> = (0..indexes.len()).map(|position| classification.to_embed(position)).collect();
    let mut unique: Vec<&TargetRow> = Vec::new();
    for row in to_embed.iter().flatten() {
        if !unique.iter().any(|seen| seen.attachment_key == row.attachment_key) {
            unique.push(row);
        }
    }
    let targets: Vec<(usize, &TargetRow)> = unique.iter().copied().enumerate().collect();
    let counts: BTreeMap<&str, crate::semantic::pages::PageCount> = service
        .weigh(&targets, progress)
        .await
        .into_iter()
        .filter_map(|(id, count)| Some((unique.get(id)?.attachment_key.as_str(), count)))
        .collect();

    // What the caches already hold for the PDFs whose MinerU result is cached.
    let cache_dir = &resolved.storage().cache_dir;
    let checkable: Vec<&TargetRow> =
        unique.iter().copied().filter(|row| row.status == TargetStatus::Cached && row.prepared.is_some()).collect();
    let mut pending: BTreeMap<&str, sync::Pending> = BTreeMap::new();
    for (done, row) in checkable.iter().enumerate() {
        progress.step(Step::CheckingCachedWork {
            done,
            total: checkable.len(),
        });
        let Some(prepared) = row.prepared.as_ref() else {
            continue;
        };
        let positions: Vec<usize> = (0..indexes.len())
            .filter(|position| to_embed[*position].iter().any(|other| other.attachment_key == row.attachment_key))
            .collect();
        let Ok(structured) = service.read_cached(prepared).await else {
            continue;
        };
        let images = if settings.needs_images() {
            service.read_cached_images(prepared).await.unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        // A PDF that cannot be checked is estimated by its pages.
        if let Ok(found) = sync::pending(&settings, cache_dir, row, &structured, &images, &positions) {
            pending.insert(row.attachment_key.as_str(), found);
        }
    }

    progress.step(Step::ReadingCollection);
    let prices = resolved.price_book();
    let mut costs = BTreeMap::new();
    for (position, (index, rows)) in indexes.iter().zip(&to_embed).enumerate() {
        let collection = store.for_collection(&index.collection);
        let mut recorded = Recorded::default();
        if collection.collection_exists().await? {
            collection.scroll_usage(&mut |payload| recorded.add(payload)).await?;
        }
        let mut remaining = Remaining {
            pdf_attachments: rows.len(),
            documents: coverage
                .get(&index.name)
                .and_then(|coverage| coverage.documents.as_ref())
                .map_or(0, |documents| documents.to_write),
            ..Remaining::default()
        };
        for row in rows {
            let Some(count) = counts.get(row.attachment_key.as_str()) else {
                continue;
            };
            remaining.pages += u64::from(count.pages);
            let Some(found) = pending.get(row.attachment_key.as_str()) else {
                remaining.pages_estimated |= count.estimated;
                continue;
            };
            remaining.checked_pages += u64::from(count.pages);
            for ((_, target), missing) in found.enrichment.iter().filter(|((at, _), _)| *at == position) {
                *remaining.enrichment_requests.entry(target.as_str().to_owned()).or_default() += *missing as u64;
            }
            for ((_, vector), texts) in found.vectors.iter().filter(|((at, _), _)| *at == position) {
                *remaining.vector_texts.entry(vector.clone()).or_default() += *texts as u64;
            }
        }
        let cost = index_cost(resolved.profiles(), index, enrichment.as_ref(), &recorded, &remaining, &prices);
        costs.insert(index.name.clone(), cost);
    }
    let costs = IndexCosts {
        indexes: costs,
    };
    Ok((coverage, Section::Ok(costs), items))
}

async fn cache_section(
    directory: std::path::PathBuf,
    usage: impl FnOnce() -> std::io::Result<Usage> + Send + 'static,
) -> Section<CacheSection> {
    match tokio::task::spawn_blocking(usage).await {
        Ok(Ok(usage)) => Section::Ok(CacheSection {
            directory: directory.display().to_string(),
            usage,
        }),
        Ok(Err(error)) => Section::error(format!("reading {}: {error}", directory.display())),
        Err(error) => Section::error(error),
    }
}

impl StatusReport {
    /// A section failed, or some listing or lookup did.
    pub(crate) fn is_failure(&self) -> bool {
        self.qdrant.ok().is_none()
            || self.zotero.ok().is_none_or(|listing| listing.failed > 0)
            || self.coverage.ok().is_none()
            || self.index_cost.ok().is_none()
            || self.mineru_cache.ok().is_none()
            || self.enrichment_cache.ok().is_none()
            || self.embedding_cache.ok().is_none()
            || self.translator_cache.ok().is_none()
    }

    /// The human-readable report.
    pub(crate) fn text(&self) -> String {
        let scope = if self.scope.all {
            "--all".to_owned()
        } else {
            let collections = self.scope.collections.iter().map(|name| format!("--collection {:?}", safe_text(name)));
            let items = self.scope.items.iter().map(|item| format!("--item {:?}", safe_text(item)));
            collections.chain(items).collect::<Vec<_>>().join(" ")
        };
        let mut rows = self.configuration.rows();
        rows.push(("scope", scope));
        let mut out =
            format!("{}\n{}", title("laboro index status", Stream::Stdout), key_values(&rows, Stream::Stdout));
        section(&mut out, "Qdrant", &self.qdrant, |status| {
            let mut rows = vec![
                ("server".to_owned(), status.server_version.clone()),
                ("dashboard".to_owned(), status.dashboard.clone()),
            ];
            for (name, index) in &status.indexes {
                let collection = &index.status;
                let state = if collection.exists {
                    let size = index.size.map_or_else(
                        || "size unknown".to_owned(),
                        |size| {
                            format!(
                                "vectors {}, payload {}",
                                format::bytes(size.vectors_bytes),
                                format::bytes(size.payload_bytes)
                            )
                        },
                    );
                    let layout = if collection.differences.is_empty() {
                        "layout matches config".to_owned()
                    } else {
                        format!(
                            "{}; run `laboro index rebuild --all --index {name}`",
                            changed(
                                &format!("layout differs ({})", collection.differences.join("; ")),
                                Change::Modify,
                                Stream::Stdout
                            )
                        )
                    };
                    format!("{}, {size}, {layout}", format::counted(collection.points.unwrap_or(0), "point"))
                } else {
                    "does not exist".to_owned()
                };
                rows.push((format!("index {name}"), format!("{} {state}", safe_text(&collection.collection))));
            }
            if let Some(error) = &status.telemetry_error {
                rows.push(("sizes".to_owned(), format!("unknown: {error}")));
            }
            rows
        });
        section(&mut out, "Zotero", &self.zotero, |listing| {
            vec![
                ("PDF attachments".to_owned(), format::count(listing.pdf_attachments as u64)),
                ("skipped".to_owned(), format::count(listing.skipped as u64)),
                ("failed lookups".to_owned(), format::count(listing.failed as u64)),
            ]
        });
        section(&mut out, "Coverage", &self.coverage, |coverage| {
            // A scoped status knows only what a sync removes whatever its scope (trashed items).
            let removed = if self.scope.all {
                "not in library"
            } else {
                "to remove"
            };
            let mut rows = Vec::new();
            for (name, coverage) in coverage {
                let share = coverage
                    .up_to_date_percent
                    .map_or_else(String::new, |percent| format!(" ({})", format::percent(percent / 100.0)));
                let mut parts = vec![
                    format!("{} up to date{share}", format::count(coverage.up_to_date as u64)),
                    counted_change(coverage.reindex, "to re-index", Change::Modify),
                    counted_change(coverage.update_metadata, "metadata updates", Change::Modify),
                    counted_change(coverage.not_indexed, "not indexed", Change::Add),
                ];
                match coverage.no_longer_in_library {
                    Some(count) => parts.push(counted_change(count, removed, Change::Delete)),
                    None if self.scope.all => parts.push("not in library unknown (incomplete listing)".to_owned()),
                    None => {}
                }
                rows.push((format!("{name} chunks"), parts.join(", ")));
                if let Some(documents) = &coverage.documents {
                    let mut parts = vec![
                        format!(
                            "{} of {} up to date",
                            format::count(documents.up_to_date as u64),
                            format::count(documents.items as u64)
                        ),
                        counted_change(documents.to_write, "to write", Change::Add),
                    ];
                    if let Some(count) = documents.no_longer_in_library {
                        parts.push(counted_change(count, removed, Change::Delete));
                    }
                    rows.push((format!("{name} documents"), parts.join(", ")));
                }
            }
            rows
        });
        section(&mut out, "Index cost", &self.index_cost, cost_rows);
        section(&mut out, "MinerU cache", &self.mineru_cache, |cache| cache_rows(cache, "results"));
        section(&mut out, "Enrichment cache", &self.enrichment_cache, |cache| cache_rows(cache, "outputs"));
        section(&mut out, "Embedding cache", &self.embedding_cache, |cache| cache_rows(cache, "vector files"));
        section(&mut out, "Translator cache", &self.translator_cache, |cache| cache_rows(cache, "answers"));
        if let Some(count) = self.state_tags {
            section(&mut out, "State tags", &Section::Ok(count), |count| {
                vec![("updated".into(), format!("{count} items"))]
            });
        }
        out
    }
}

/// Per index: each dense vector and the enrichment with what is recorded and its rate, then the
/// estimate for the rest of the scope, then the index's totals.
fn cost_rows(costs: &IndexCosts) -> Vec<(String, String)> {
    let cost = crate::format::usd;
    let mut rows = Vec::new();
    for (name, index) in &costs.indexes {
        for (vector, usage) in &index.vectors {
            let label = format!("{name} › {vector} › {}", usage.endpoint);
            let noun = if usage.image {
                "image token"
            } else {
                "token"
            };
            let points = format::counted(usage.points, "point");
            let recorded = match usage.tokens {
                Some(tokens) => format!("{} in {points}, {}", format::counted(tokens, noun), cost(usage.cost)),
                None if usage.points > 0 => format!("{points}, {}; tokens not reported", cost(usage.cost)),
                None => "no usage recorded".to_owned(),
            };
            let per = match (usage.tokens_per_page, usage.tokens_per_document) {
                (Some(rate_), _) => format!("; {} {noun}s per page", format::rate(rate_)),
                (_, Some(rate_)) => format!("; {} {noun}s per document", format::rate(rate_)),
                _ => String::new(),
            };
            rows.push((label, format!("{recorded}{per}")));
            let units = if usage.level.is_attachment() {
                index.estimate.pages
            } else {
                index.estimate.documents as u64
            };
            if units > 0 {
                let covered = |texts: u64| {
                    if usage.level.is_attachment() {
                        covering(texts, "text", &index.estimate)
                    } else {
                        Some(format::counted(units, "document"))
                    }
                };
                let estimate = usage.estimate.map_or_else(
                    || "unavailable (nothing recorded yet)".to_owned(),
                    |estimate| match covered(estimate.texts) {
                        None => "all cached".to_owned(),
                        Some(covered) => {
                            let tokens = estimate.tokens.map_or_else(String::new, |tokens| {
                                format!("{}, ", approx(&format::counted(tokens, noun), Stream::Stdout))
                            });
                            format!("{tokens}{} for {covered}", approx_cost(estimate.cost))
                        }
                    },
                );
                rows.push(("  to index".to_owned(), estimate));
            }
        }
        for (target, enrichment) in &index.enrichment {
            let label = format!("{name} › enrichment {target} › {}", safe_text(&enrichment.model));
            let recorded = match (enrichment.input_tokens, enrichment.output_tokens) {
                (Some(input), Some(output)) => format!(
                    "{}{}, {} out tokens in {}, {}",
                    format::count(input),
                    super::usage::input_suffix(enrichment.cached_input_tokens, enrichment.cache_write_tokens),
                    format::count(output),
                    format::counted(enrichment.points, "point"),
                    cost(enrichment.cost)
                ),
                _ => "no usage recorded".to_owned(),
            };
            let per = match (enrichment.input_tokens_per_page, enrichment.output_tokens_per_page) {
                (Some(input), Some(output)) => {
                    format!("; {} in, {} out per page", format::rate(input), format::rate(output))
                }
                _ => String::new(),
            };
            rows.push((label, format!("{recorded}{per}")));
            if index.estimate.pages > 0 {
                let estimate = enrichment.estimate.map_or_else(
                    || "unavailable (nothing recorded yet)".to_owned(),
                    |estimate| match covering(estimate.requests, "request", &index.estimate) {
                        None => "all cached".to_owned(),
                        Some(covered) => format!(
                            "{} in, {} out tokens, {} for {covered}",
                            approx(&format::count(estimate.input_tokens), Stream::Stdout),
                            approx(&format::count(estimate.output_tokens), Stream::Stdout),
                            approx_cost(estimate.cost),
                        ),
                    },
                );
                rows.push(("  to index".to_owned(), estimate));
            }
        }
        let mut total = format!(
            "{} for {} ({})",
            cost(index.cost),
            counted(index.attachments, "PDF"),
            counted(index.pages, "page")
        );
        if index.points_without_usage > 0 {
            let points = counted(index.points_without_usage, "point");
            total.push_str(&format!("; {points} indexed before usage was recorded"));
        }
        rows.push((format!("{name} cost"), total));
        rows.push((
            format!("{name} to index"),
            format!(
                "{} ({}), {}: {}",
                counted(index.estimate.pdf_attachments, "PDF"),
                approx_if(counted(index.estimate.pages, "page"), index.estimate.pages_estimated),
                counted(index.estimate.documents, "document"),
                approx_cost(index.estimate.cost)
            ),
        ));
    }
    rows
}

/// What an attachment-level estimate covers: the uncached texts or requests of the PDFs checked
/// against the caches, then the pages of the others; `None` when that is nothing.
fn covering(count: u64, noun: &str, scope: &ScopeEstimate) -> Option<String> {
    let unchecked = scope.pages.saturating_sub(scope.checked_pages);
    let mut parts = Vec::new();
    if count > 0 {
        parts.push(format::counted(count, noun));
    }
    if unchecked > 0 {
        parts.push(approx_if(format::counted(unchecked, "page"), scope.pages_estimated));
    }
    (!parts.is_empty()).then(|| parts.join(" + "))
}

/// An estimated cost: `≈ $1.20`; an exact `$0` and `unknown` go without `≈`.
fn approx_cost(cost: Option<f64>) -> String {
    match cost {
        Some(value) if value != 0.0 => approx(&format::usd(cost), Stream::Stdout),
        _ => format::usd(cost),
    }
}

/// `value` marked with `≈` when it is `estimated`.
fn approx_if(value: String, estimated: bool) -> String {
    if estimated {
        approx(&value, Stream::Stdout)
    } else {
        value
    }
}

/// `3 to re-index`, coloured as the change it stands for unless it is zero.
fn counted_change(count: usize, what: &str, change: Change) -> String {
    let text = format!("{} {what}", format::count(count as u64));
    if count == 0 {
        text
    } else {
        changed(&text, change, Stream::Stdout)
    }
}

/// `1 PDF`, `2 PDFs`, `1.2K pages`.
fn counted(count: impl TryInto<u64>, noun: &str) -> String {
    format::counted(count.try_into().unwrap_or(u64::MAX), noun)
}

fn cache_rows(cache: &CacheSection, noun: &str) -> Vec<(String, String)> {
    vec![
        (
            "entries".to_owned(),
            format!("{} {noun}, {}", format::count(cache.usage.entries), format::bytes(cache.usage.bytes)),
        ),
        ("directory".to_owned(), cache.directory.clone()),
    ]
}

fn section<T>(out: &mut String, heading: &str, section: &Section<T>, rows: impl FnOnce(&T) -> Vec<(String, String)>) {
    out.push('\n');
    out.push_str(&title(heading, Stream::Stdout));
    out.push('\n');
    match section {
        Section::Ok(value) => {
            let rows = rows(value);
            let rows: Vec<(&str, String)> = rows.iter().map(|(label, value)| (label.as_str(), value.clone())).collect();
            out.push_str(&key_values(&rows, Stream::Stdout));
        }
        Section::Error {
            error,
        } => out.push_str(&key_values(&[("error", error.clone())], Stream::Stdout)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::delivery::output::{EndpointSummary, IndexSummary};
    use crate::semantic::qdrant::VectorSchema;
    use crate::semantic::usage::Prices;

    /// The `context` target on a local model.
    fn context_enrichment() -> enrich::EnrichmentConfig {
        let model = enrich::ChatModel {
            name: "local".into(),
            base_url: "http://localhost:11434/v1".parse().expect("url"),
            model: "gemma4:e2b".into(),
            cache_as: None,
            api_key_env: None,
            vision: false,
            reasoning_effort: None,
            max_output_tokens: 4096,
            concurrency: 4,
            timeout: std::time::Duration::from_secs(120),
            prices: Prices::default(),
        };
        enrich::EnrichmentConfig {
            targets: BTreeMap::from([(
                enrich::Target::Context,
                enrich::TargetConfig {
                    model,
                    window_chars: 6000,
                    region_chars: 3200,
                },
            )]),
        }
    }

    fn prices() -> PriceBook {
        PriceBook {
            prices: BTreeMap::from([(
                (Kind::Embedding, "qwen3".to_owned()),
                (
                    "qwen3-embedding:0.6b".to_owned(),
                    Prices {
                        per_million_input_tokens: Some(0.02),
                        ..Prices::default()
                    },
                ),
            )]),
        }
    }

    /// The spec's partly indexed library: 100 PDFs of 1000 pages with 400,000 `body` tokens, and
    /// 50 PDFs of 600 pages not indexed.
    fn partly_indexed() -> IndexCost {
        partly_indexed_with(Remaining {
            pdf_attachments: 50,
            pages: 600,
            pages_estimated: false,
            documents: 5,
            ..Remaining::default()
        })
    }

    fn partly_indexed_with(remaining: Remaining) -> IndexCost {
        let profiles = crate::config::sample_profiles();
        let mut recorded = Recorded::default();
        for n in 0..100 {
            recorded.add(&json!({"zotero": {"attachment": {"key": format!("A{n:03}")}}, "chunk": {"pages": [10]},
                "index": {"level": "chunk", "usage": {"vectors": {"body": {"tokens": 4000}}}}}));
        }
        for _ in 0..10 {
            recorded.add(&json!({"index": {"level": "document", "usage": {"vectors": {"paper": {"tokens": 100}}}}}));
        }
        recorded.add(&json!({"index": {"level": "chunk"}}));
        index_cost(&profiles, &profiles.indexes["main"], Some(&context_enrichment()), &recorded, &remaining, &prices())
    }

    #[test]
    fn index_cost_reports_rates_and_estimates_the_rest_by_pages() {
        let cost = partly_indexed();
        assert_eq!((cost.attachments, cost.pages, cost.points_without_usage), (100, 1000, 1));
        let body = &cost.vectors["body"];
        assert_eq!((body.points, body.tokens, body.tokens_per_page), (100, Some(400_000), Some(400.0)));
        let estimate = body.estimate.expect("estimate");
        assert_eq!(estimate.tokens, Some(240_000));
        assert!((estimate.cost.expect("priced") - 0.0048).abs() < 1e-12);
        let paper = &cost.vectors["paper"];
        assert_eq!((paper.tokens_per_document, paper.estimate.and_then(|e| e.tokens)), (Some(100.0), Some(500)));
        assert!(!cost.vectors.contains_key("keywords"), "BM25 is computed by Qdrant");
        let enrichment = &cost.enrichment["context"];
        assert_eq!((enrichment.points, enrichment.estimate), (0, None), "nothing recorded: no estimate");
        assert!((body.cost.expect("priced") - 0.008).abs() < 1e-12);
        assert_eq!(enrichment.cost, None, "enrichment is configured but not recorded");
        assert_eq!(cost.cost, None);
        assert_eq!(cost.estimate.cost, None, "the enrichment estimate is unavailable");
    }

    #[test]
    fn checked_pdfs_are_estimated_by_their_uncached_texts() {
        let remaining = |checked_pages, texts| Remaining {
            pdf_attachments: 50,
            pages: 600,
            documents: 5,
            checked_pages,
            vector_texts: BTreeMap::from([("body".to_owned(), texts)]),
            ..Remaining::default()
        };
        // 400 unchecked pages at 400 tokens per page, and 50 texts at 4000 tokens per point.
        let partly = partly_indexed_with(remaining(200, 50)).vectors["body"].estimate.expect("estimate");
        assert_eq!((partly.tokens, partly.texts), (Some(360_000), 50));
        let cached = partly_indexed_with(remaining(600, 0));
        let estimate = cached.vectors["body"].estimate.expect("estimate");
        assert_eq!((estimate.tokens, estimate.cost), (Some(0), Some(0.0)), "everything is cached");
        let scope = ScopeEstimate {
            pdf_attachments: 50,
            pages: 600,
            pages_estimated: false,
            checked_pages: 600,
            documents: 5,
            cost: None,
        };
        assert_eq!(covering(estimate.texts, "text", &scope), None);
        let scope = ScopeEstimate {
            checked_pages: 200,
            ..scope
        };
        assert_eq!(covering(50, "text", &scope).as_deref(), Some("50 texts + 400 pages"));
    }

    /// `main` with 10 indexed PDFs of 100 pages whose `body` points record `usage`, and 5 PDFs of
    /// 50 pages to index.
    fn body_recorded(usage: serde_json::Value) -> VectorCost {
        let profiles = crate::config::sample_profiles();
        let mut recorded = Recorded::default();
        for n in 0..10 {
            recorded.add(&json!({"zotero": {"attachment": {"key": format!("A{n:03}")}}, "chunk": {"pages": [10]},
                "index": {"level": "chunk", "usage": {"vectors": {"body": usage}}}}));
        }
        let remaining = Remaining {
            pdf_attachments: 5,
            pages: 50,
            ..Remaining::default()
        };
        index_cost(&profiles, &profiles.indexes["main"], None, &recorded, &remaining, &prices()).vectors["body"].clone()
    }

    #[test]
    fn image_tokens_count_as_the_vectors_tokens() {
        let body = body_recorded(json!({"image_tokens": 700}));
        assert_eq!((body.tokens, body.tokens_per_page), (Some(7_000), Some(70.0)));
        assert_eq!(body.estimate.and_then(|estimate| estimate.tokens), Some(3_500));
    }

    #[test]
    fn a_provider_cost_without_tokens_is_estimated_by_cost() {
        let body = body_recorded(json!({"cost": 0.002}));
        assert_eq!((body.tokens, body.tokens_per_page), (None, None), "no tokens reported");
        assert!((body.cost.expect("charged") - 0.02).abs() < 1e-12);
        let estimate = body.estimate.expect("estimated from the cost");
        assert_eq!(estimate.tokens, None);
        assert!((estimate.cost.expect("cost") - 0.01).abs() < 1e-12, "{estimate:?}");
    }

    #[test]
    fn nothing_indexed_has_no_estimate() {
        let profiles = crate::config::sample_profiles();
        let remaining = Remaining {
            pdf_attachments: 3,
            pages: 30,
            pages_estimated: true,
            documents: 3,
            ..Remaining::default()
        };
        let cost = index_cost(&profiles, &profiles.indexes["main"], None, &Recorded::default(), &remaining, &prices());
        assert_eq!(cost.vectors["body"].estimate, None);
        assert_eq!(cost.vectors["body"].tokens, None);
        assert_eq!(cost.estimate.cost, None);
        assert_eq!(cost.cost, Some(0.0), "an empty index cost nothing");
    }

    fn report() -> StatusReport {
        StatusReport {
            configuration: ConfigSummary {
                file: Some("/home/u/.config/laboro/config.toml".into()),
                zotero_library: "users/0".into(),
                zotero_local_api: "http://localhost:23119/api/".into(),
                qdrant_url: "http://localhost:6334/".into(),
                embeddings: BTreeMap::from([(
                    "qwen3".to_owned(),
                    EndpointSummary {
                        model: "qwen3-embedding:0.6b".into(),
                        url: "http://localhost:11434/v1".into(),
                        dimensions: 1024,
                        concurrency: 4,
                        batch_size: 32,
                    },
                )]),
                indexes: BTreeMap::from([(
                    "main".to_owned(),
                    IndexSummary {
                        collection: "laboro_main".into(),
                        vectors: vec!["body".into(), "keywords".into(), "paper".into()],
                        details: vec!["qwen3".into(), "bm25 (english)".into(), "qwen3, document: title".into()],
                    },
                )]),
                mineru_url: "http://127.0.0.1:8000/".into(),
                mineru_tier: "standard".into(),
                mineru_concurrency: 2,
                enrichment: BTreeMap::from([(
                    "context".to_owned(),
                    crate::delivery::output::ModelSummary {
                        name: "local".into(),
                        model: "gemma4:e2b".into(),
                        url: "http://localhost:11434/v1".into(),
                        concurrency: 4,
                    },
                )]),
                profiles: vec!["hybrid".into(), "papers".into()],
            },
            scope: Scope {
                all: true,
                collections: Vec::new(),
                items: Vec::new(),
            },
            qdrant: Section::Ok(QdrantStatus {
                server_version: "1.20.3".into(),
                dashboard: "http://localhost:6333/dashboard".into(),
                indexes: BTreeMap::from([(
                    "main".to_owned(),
                    IndexCollection {
                        status: CollectionStatus {
                            collection: "laboro_main".into(),
                            exists: true,
                            points: Some(5120),
                            vectors: Some(VectorSchema {
                                dense: BTreeMap::from([("body".to_owned(), 1024), ("paper".to_owned(), 1024)]),
                                bm25: ["keywords".to_owned()].into(),
                            }),
                            differences: Vec::new(),
                        },
                        size: Some(CollectionSize {
                            vectors_bytes: 3_546_010,
                            payload_bytes: 1_011_840,
                        }),
                    },
                )]),
                telemetry_error: None,
            }),
            zotero: Section::Ok(Listing {
                pdf_attachments: 50,
                skipped: 2,
                failed: 0,
            }),
            coverage: Section::Ok(BTreeMap::from([("main".to_owned(), {
                let mut coverage = Coverage::count(
                    std::iter::repeat_n(sync::Action::Unchanged, 40)
                        .chain(std::iter::repeat_n(sync::Action::Reindex, 3))
                        .chain(std::iter::repeat_n(sync::Action::Index, 7)),
                    2,
                    0,
                    Some(&sync::Deletion::Delete(vec!["GONE0001".into()])),
                );
                coverage.documents = Some(sync::DocumentCoverage {
                    items: 60,
                    up_to_date: 58,
                    to_write: 2,
                    no_longer_in_library: Some(0),
                });
                coverage
            })])),
            index_cost: Section::Ok(IndexCosts {
                indexes: BTreeMap::from([("main".to_owned(), partly_indexed())]),
            }),
            mineru_cache: Section::Ok(CacheSection {
                directory: "/cache/laboro/mineru".into(),
                usage: Usage {
                    entries: 47,
                    bytes: 123_456_789,
                },
            }),
            enrichment_cache: Section::Ok(CacheSection {
                directory: "/cache/laboro/enrichment".into(),
                usage: Usage::default(),
            }),
            embedding_cache: Section::Ok(CacheSection {
                directory: "/cache/laboro/embeddings".into(),
                usage: Usage {
                    entries: 94,
                    bytes: 9_000_000,
                },
            }),
            translator_cache: Section::Ok(CacheSection {
                directory: "/cache/laboro/translator".into(),
                usage: Usage {
                    entries: 3,
                    bytes: 4096,
                },
            }),
            state_tags: None,
        }
    }

    #[test]
    fn json_shape() {
        let report = report();
        assert!(!report.is_failure());
        insta::assert_snapshot!("status-report-json", serde_json::to_string_pretty(&report).expect("serializes"));
    }

    #[test]
    fn a_failed_section_is_reported_and_fails_the_command() {
        let mut report = report();
        report.qdrant = Section::error("Qdrant at http://localhost:6334: connection refused");
        report.coverage = Section::error("needs Qdrant (see the qdrant section)");
        assert!(report.is_failure());
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["qdrant"]["status"], "error");
        assert_eq!(json["qdrant"]["error"], "Qdrant at http://localhost:6334: connection refused");
        assert_eq!(json["zotero"]["status"], "ok", "other sections are still reported");
        assert_eq!(json["mineru_cache"]["entries"], 47);
        let text = report.text();
        assert!(text.contains("Qdrant\n  error  Qdrant at http://localhost:6334: connection refused\n"), "{text}");
        assert!(text.contains("MinerU cache\n  entries    47 results, 117.7 MiB\n"), "{text}");
    }

    #[test]
    fn failed_lookups_fail_the_command() {
        let mut report = report();
        report.zotero = Section::Ok(Listing {
            pdf_attachments: 1,
            skipped: 0,
            failed: 1,
        });
        assert!(report.is_failure());
    }

    #[test]
    fn text_report_shows_the_share_and_absent_attachments() {
        let text = report().text();
        assert!(
            text.starts_with("laboro index status\n  configuration  /home/u/.config/laboro/config.toml\n"),
            "{text}"
        );
        assert!(text.contains("  profiles       hybrid, papers\n  scope          --all\n"), "{text}");
        assert!(
            text.contains(
                "  main chunks     40 up to date (80%), 3 to re-index, 0 metadata updates, 7 not indexed, 1 not in \
                 library\n"
            ),
            "{text}"
        );
        assert!(text.contains("  main documents  58 of 60 up to date, 2 to write, 0 not in library\n"), "{text}");
        assert!(
            text.contains(
                "  index main  laboro_main 5.1K points, vectors 3.4 MiB, payload 988.1 KiB, layout matches config\n"
            ),
            "{text}"
        );
        assert!(text.contains("Embedding cache\n  entries    94 vector files, 8.6 MiB\n"), "{text}");
        assert!(
            text.contains(
                "  main › body › qwen3                     400K tokens in 100 points, $0.008; 400 tokens per page\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("    to index                              ≈ 240K tokens, ≈ $0.0048 for 600 pages\n"),
            "{text}"
        );
        assert!(
            text.contains("  main to index                           50 PDFs (600 pages), 5 documents: unknown\n"),
            "{text}"
        );
    }

    #[test]
    fn a_failed_telemetry_leaves_the_sizes_unknown() {
        let mut report = report();
        let Section::Ok(qdrant) = &mut report.qdrant else {
            panic!("the fixture's Qdrant section is ok");
        };
        qdrant.telemetry_error = Some("qdrant request to http://localhost:6333 failed: connection refused".into());
        for index in qdrant.indexes.values_mut() {
            index.size = None;
        }
        assert!(!report.is_failure(), "sizes are not worth failing the command");
        let text = report.text();
        assert!(
            text.contains("  index main  laboro_main 5.1K points, size unknown, layout matches config\n"),
            "{text}"
        );
        assert!(text.contains("  sizes       unknown: qdrant request to http://localhost:6333 failed"), "{text}");
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(json["qdrant"]["indexes"]["main"]["size"], serde_json::Value::Null);
    }

    #[test]
    fn estimated_page_counts_and_costs_are_marked() {
        let mut cost = partly_indexed();
        cost.estimate.pages_estimated = true;
        cost.estimate.cost = Some(1.2);
        let text = cost_rows(&IndexCosts {
            indexes: BTreeMap::from([("main".to_owned(), cost)]),
        })
        .into_iter()
        .map(|(label, value)| format!("{label}: {value}\n"))
        .collect::<String>();
        assert!(text.contains("main to index: 50 PDFs (≈ 600 pages), 5 documents: ≈ $1.20\n"), "{text}");
        let recorded = text.lines().find(|line| line.starts_with("main cost: ")).expect("cost row");
        assert!(!recorded.contains('≈'), "recorded costs go without ≈: {recorded}");
    }

    #[test]
    fn listing_counts_follow_sync() {
        use crate::semantic::extract::TargetRow;
        let plan = ExtractPlan {
            rows: vec![
                TargetRow::new("P1".into(), "A1".into()),
                TargetRow::new("P2".into(), String::new()),
                TargetRow::new("P3".into(), "A3".into()),
            ],
            parents: Vec::new(),
            withdrawn: Default::default(),
            excluded: Vec::new(),
        };
        assert_eq!(
            Listing::of(&plan),
            Listing {
                pdf_attachments: 0,
                skipped: 2,
                failed: 1
            }
        );
    }
}
