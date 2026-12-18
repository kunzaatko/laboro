//! `index status`: a read-only report of the configuration, Qdrant, library coverage and caches.
//!
//! Status never contacts MinerU or an embedding endpoint, never writes and takes no lock. On a
//! terminal, a spinner names the step it is on while it collects. Each
//! section is gathered on its own: a failing service fills its section with the error (naming the
//! configured URL) and the report goes on. Coverage classifies the listing with the same planner
//! as `index sync --dry-run`, per index.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::output::{ConfigSummary, key_values};
use crate::config::ResolvedConfig;
use crate::semantic::cache::{MineruCache, Usage};
use crate::semantic::embedding_cache::EmbeddingCache;
use crate::semantic::enrich;
use crate::semantic::extract::{ExtractPlan, SelectorUnion};
use crate::semantic::profiles::IndexConfig;
use crate::semantic::progress::{Progress, Step};
use crate::semantic::qdrant::{CollectionStatus, QdrantStore};
use crate::semantic::sync::{self, Coverage};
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
    /// By index name.
    pub(crate) indexes: BTreeMap<String, CollectionStatus>,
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
    pub(crate) mineru_cache: Section<CacheSection>,
    pub(crate) enrichment_cache: Section<CacheSection>,
    pub(crate) embedding_cache: Section<CacheSection>,
    pub(crate) translator_cache: Section<CacheSection>,
}

/// Gathers every section for the indexes named in `index_names` (all when empty), naming each step
/// through `progress`. Failures end up in their section, never in the result.
pub(crate) async fn gather(
    file: Option<&Path>,
    resolved: &ResolvedConfig,
    selectors: &SelectorUnion,
    index_names: &[String],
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
    let plan = match super::cli::extract_service(resolved, false).await {
        Ok(service) => service.plan(selectors, progress).await.map_err(anyhow::Error::from),
        Err(error) => Err(error),
    }
    .map_err(|error| format!("Zotero at {zotero_url}: {error:#}"));
    let zotero = match &plan {
        Ok(plan) => Section::Ok(Listing::of(plan)),
        Err(error) => Section::error(error),
    };
    let coverage = match (&plan, &store, qdrant.ok(), &indexes) {
        (Err(_), ..) => Section::error("needs the Zotero listing (see the zotero section)"),
        (_, Err(_), ..) | (_, _, None, _) | (.., Err(_)) => Section::error("needs Qdrant (see the qdrant section)"),
        (Ok(plan), Ok(store), Some(_), Ok(indexes)) => {
            match coverage(resolved, plan, store, indexes, selectors, progress).await {
                Ok(coverage) => Section::Ok(coverage),
                Err(error) => Section::error(format!("{error:#}")),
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
        mineru_cache,
        enrichment_cache,
        embedding_cache,
        translator_cache,
    }
}

/// The server version and each index's collection compared with its configured vectors.
async fn qdrant_status(
    resolved: &ResolvedConfig,
    store: &QdrantStore,
    indexes: &[IndexConfig],
) -> anyhow::Result<QdrantStatus> {
    let server_version = store.server_version().await?;
    let mut statuses = BTreeMap::new();
    for index in indexes {
        // Dense sizes come from the configuration only: status never probes an endpoint.
        let desired = sync::vector_schema(resolved.profiles(), index, &|endpoint| {
            resolved.profiles().embeddings.get(endpoint).and_then(|config| config.dimensions).map(u64::from)
        });
        let status = store.for_collection(&index.collection).collection_status(&desired).await?;
        statuses.insert(index.name.clone(), status);
    }
    Ok(QdrantStatus {
        server_version,
        indexes: statuses,
    })
}

/// Classifies the listing against each index's collection like a dry run, with the deletion guard
/// lifted so that every indexed attachment and item missing from the library is counted.
async fn coverage(
    resolved: &ResolvedConfig,
    plan: &ExtractPlan,
    store: &QdrantStore,
    indexes: &[IndexConfig],
    selectors: &SelectorUnion,
    progress: &dyn Progress,
) -> anyhow::Result<BTreeMap<String, Coverage>> {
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
    };
    let classification = sync::classify_targets(plan, &states, &settings, selectors.all, true);
    Ok(indexes
        .iter()
        .enumerate()
        .map(|(position, index)| (index.name.clone(), classification.coverage(position)))
        .collect())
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
        let mut out = format!("laboro index status\n{}", key_values(&rows));
        section(&mut out, "Qdrant", &self.qdrant, |status| {
            let mut rows = vec![("server".to_owned(), status.server_version.clone())];
            for (name, collection) in &status.indexes {
                let state = if !collection.exists {
                    "does not exist".to_owned()
                } else if collection.differences.is_empty() {
                    format!("{} points, vectors match", collection.points.unwrap_or(0))
                } else {
                    format!(
                        "{} points, vectors differ ({}); run `laboro index rebuild --index {name}`",
                        collection.points.unwrap_or(0),
                        collection.differences.join("; ")
                    )
                };
                rows.push((format!("index {name}"), format!("{} {state}", safe_text(&collection.collection))));
            }
            rows
        });
        section(&mut out, "Zotero", &self.zotero, |listing| {
            vec![
                ("PDF attachments".to_owned(), listing.pdf_attachments.to_string()),
                ("skipped".to_owned(), listing.skipped.to_string()),
                ("failed lookups".to_owned(), listing.failed.to_string()),
            ]
        });
        section(&mut out, "Coverage", &self.coverage, |coverage| {
            let mut rows = Vec::new();
            for (name, coverage) in coverage {
                let share = coverage.up_to_date_percent.map_or_else(String::new, |percent| format!(" ({percent:.1}%)"));
                let mut parts = vec![
                    format!("{} up to date{share}", coverage.up_to_date),
                    format!("{} to re-index", coverage.reindex),
                    format!("{} metadata updates", coverage.update_metadata),
                    format!("{} not indexed", coverage.not_indexed),
                ];
                if self.scope.all {
                    parts.push(coverage.no_longer_in_library.map_or_else(
                        || "not in library unknown (incomplete listing)".to_owned(),
                        |count| format!("{count} not in library"),
                    ));
                }
                rows.push((format!("{name} chunks"), parts.join(", ")));
                if let Some(documents) = &coverage.documents {
                    let mut parts = vec![
                        format!("{} of {} up to date", documents.up_to_date, documents.items),
                        format!("{} to write", documents.to_write),
                    ];
                    if let Some(count) = documents.no_longer_in_library {
                        parts.push(format!("{count} not in library"));
                    }
                    rows.push((format!("{name} documents"), parts.join(", ")));
                }
            }
            rows
        });
        section(&mut out, "MinerU cache", &self.mineru_cache, |cache| cache_rows(cache, "results"));
        section(&mut out, "Enrichment cache", &self.enrichment_cache, |cache| cache_rows(cache, "outputs"));
        section(&mut out, "Embedding cache", &self.embedding_cache, |cache| cache_rows(cache, "vector files"));
        section(&mut out, "Translator cache", &self.translator_cache, |cache| cache_rows(cache, "answers"));
        out
    }
}

fn cache_rows(cache: &CacheSection, noun: &str) -> Vec<(String, String)> {
    vec![
        ("entries".to_owned(), format!("{} {noun}, {}", cache.usage.entries, indicatif::HumanBytes(cache.usage.bytes))),
        ("directory".to_owned(), cache.directory.clone()),
    ]
}

fn section<T>(out: &mut String, title: &str, section: &Section<T>, rows: impl FnOnce(&T) -> Vec<(String, String)>) {
    out.push('\n');
    out.push_str(title);
    out.push('\n');
    match section {
        Section::Ok(value) => {
            let rows = rows(value);
            let rows: Vec<(&str, String)> = rows.iter().map(|(label, value)| (label.as_str(), value.clone())).collect();
            out.push_str(&key_values(&rows));
        }
        Section::Error {
            error,
        } => out.push_str(&key_values(&[("error", error.clone())])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery::output::{EndpointSummary, IndexSummary};
    use crate::semantic::qdrant::VectorSchema;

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
                        dimensions: Some(1024),
                        concurrency: 4,
                    },
                )]),
                indexes: BTreeMap::from([(
                    "main".to_owned(),
                    IndexSummary {
                        collection: "laboro_main".into(),
                        vectors: vec!["body".into(), "keywords".into(), "paper".into()],
                    },
                )]),
                mineru_url: "http://127.0.0.1:8000/".into(),
                mineru_tier: "standard".into(),
                mineru_concurrency: 2,
                enrichment_model: Some("gemma4:e2b".into()),
                enrichment_concurrency: Some(4),
                profiles: vec!["hybrid".into(), "papers".into()],
            },
            scope: Scope {
                all: true,
                collections: Vec::new(),
                items: Vec::new(),
            },
            qdrant: Section::Ok(QdrantStatus {
                server_version: "1.20.3".into(),
                indexes: BTreeMap::from([(
                    "main".to_owned(),
                    CollectionStatus {
                        collection: "laboro_main".into(),
                        exists: true,
                        points: Some(5120),
                        vectors: Some(VectorSchema {
                            dense: BTreeMap::from([("body".to_owned(), Some(1024)), ("paper".to_owned(), Some(1024))]),
                            bm25: ["keywords".to_owned()].into(),
                        }),
                        differences: Vec::new(),
                    },
                )]),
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
        assert!(text.contains("MinerU cache\n  entries    47 results, 117.74 MiB\n"), "{text}");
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
                "  main chunks     40 up to date (80.0%), 3 to re-index, 0 metadata updates, 7 not indexed, 1 not in \
                 library\n"
            ),
            "{text}"
        );
        assert!(text.contains("  main documents  58 of 60 up to date, 2 to write, 0 not in library\n"), "{text}");
        assert!(text.contains("  index main  laboro_main 5120 points, vectors match\n"), "{text}");
        assert!(text.contains("Embedding cache\n  entries    94 vector files, 8.58 MiB\n"), "{text}");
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
