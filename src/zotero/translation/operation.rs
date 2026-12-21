//! The two translation operations shared by the MCP tools and the `laboro item` commands.
//!
//! [`lookup`] translates identifiers, checks the library for duplicates and, with `add`, creates
//! the new items in batches of at most 50 and attaches an open-access PDF to each. [`enrich`]
//! resolves library items, derives an identifier for each, translates it and plans the merge; with
//! `apply` it writes one item at a time: it patches the filled fields with the item's version as
//! `If-Unmodified-Since-Version`, then attaches a PDF if the item has none. An optional [`Review`]
//! decides before each write what of the item is written, and only it may overwrite conflicts.
//! Without `add`/`apply` nothing is written or downloaded and the result is the same per-item
//! report the write would give (`design.md` D7, D8, D11).
//!
//! Reads go through the driver's selected read service (local-first); writes go through the
//! driver's selected write service: the local API when Zotero offers local writes, else the web
//! API (`local-first-writes` D1, [`Writer`]).
//! Translations and open-access lookups run `[translator].concurrency` at a time and come from the
//! translator cache when it has them (D10). A write that succeeded drops the cache entry it used;
//! `refresh` bypasses the cache.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use futures::StreamExt as _;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

use super::client::{TranslatorClient, TranslatorError};
use super::convert::{Translation, convert};
use super::identifier::{Identifier, carries_any, identifiers_of};
use super::merge::{FieldConflict, plan};
use super::pdf::{self, Candidate, PdfFinder, PdfVersion};
use super::writer::{PdfFile, Writer};
use crate::zotero::contracts::{ReadError, SearchParams, WriteError};
use crate::zotero::driver::{DriverError, SelectedReadService, ZoteroDriver};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{ItemSelector, ResolvedParentItem};
use crate::zotero::item_schema::ItemTypeCatalog;
use crate::zotero::scope::ScopeSet;
use crate::zotero::service::MAX_WRITE_OBJECTS;

/// Candidates read per library search; the exact identifier comparison decides.
const SEARCH_LIMIT: usize = 50;
/// Item types that are never added or enriched.
const NOT_REGULAR: [&str; 3] = ["attachment", "note", "annotation"];

/// What an operation is doing, for a spinner or, while identifiers are looked up, a live list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase<'a> {
    ReadingSchema,
    ReadingItems,
    LookingUp {
        done: usize,
        total: usize,
    },
    /// The lookup at `slot` (counted from 0 within the [`Phase::LookingUp`] total) started.
    Looking {
        slot: usize,
        identifier: &'a str,
    },
    /// The lookup at `slot` ended; `found` unless it failed or found nothing.
    Looked {
        slot: usize,
        found: bool,
    },
    CheckingLibrary {
        done: usize,
        total: usize,
    },
    Writing {
        done: usize,
        total: usize,
    },
    FindingPdfs {
        done: usize,
        total: usize,
    },
    AttachingPdfs {
        done: usize,
        total: usize,
    },
    /// Waiting for the user to allow local writes in Zotero.
    OpeningWriter,
}

impl fmt::Display for Phase<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadingSchema => f.write_str("reading the Zotero item schema"),
            Self::ReadingItems => f.write_str("reading the selected items"),
            Self::LookingUp {
                done,
                total,
            } => write!(f, "looking up identifiers {done}/{total}"),
            Self::Looking {
                identifier,
                ..
            } => write!(f, "looking up {identifier}"),
            Self::Looked {
                ..
            } => f.write_str("looked up an identifier"),
            Self::CheckingLibrary {
                done,
                total,
            } => write!(f, "finding identifiers in the library {done}/{total}"),
            Self::Writing {
                done,
                total,
            } => write!(f, "writing items {done}/{total}"),
            Self::FindingPdfs {
                done,
                total,
            } => write!(f, "looking for open-access PDFs {done}/{total}"),
            Self::AttachingPdfs {
                done,
                total,
            } => write!(f, "downloading and attaching PDFs {done}/{total}"),
            Self::OpeningWriter => f.write_str("opening write access (answer Zotero's prompt if it asks)"),
        }
    }
}

/// A failure of the whole operation (per-item failures are results).
#[derive(Debug, thiserror::Error)]
pub(crate) enum OperationError {
    #[error(transparent)]
    Driver(#[from] DriverError),
    #[error("reading the Zotero item schema failed: {0}")]
    Schema(String),
    #[error(transparent)]
    Selection(#[from] IndexingSourceError),
}

/// Fetches the Zotero schema (local API first) that decides the valid fields per item type.
pub(crate) async fn item_types(zotero: &ZoteroDriver) -> Result<ItemTypeCatalog, OperationError> {
    let bytes = zotero.fetch_schema().await.map_err(|error| OperationError::Schema(error.to_string()))?;
    ItemTypeCatalog::parse(&bytes).map_err(|error| OperationError::Schema(error.to_string()))
}

/// The per-item results of an operation and where they came from.
#[derive(Debug, Clone)]
pub(crate) struct Report<T> {
    pub(crate) results: Vec<T>,
    /// The API written to (`local-api` or `web-api`) when anything was written, else the read
    /// backend.
    pub(crate) source: &'static str,
    /// The highest library or item version a write returned.
    pub(crate) version: Option<i64>,
    pub(crate) warnings: Vec<String>,
}

/// Opens the writer of an operation (once, before its first write).
async fn open_writer<'a>(
    zotero: &'a ZoteroDriver,
    warnings: &mut Vec<String>,
    progress: &(dyn Fn(Phase) + Sync),
) -> Result<Writer<'a>, OperationError> {
    progress(Phase::OpeningWriter);
    let (writer, note) = Writer::select(zotero).await?;
    warnings.extend(note);
    Ok(writer)
}

// =========================================================================
// Open-access PDFs
// =========================================================================

/// What happened (or would happen) with a PDF for an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PdfStatus {
    /// The item already has a PDF attachment; nothing is looked up.
    Present,
    /// An open-access PDF is known; `add`/`apply` downloads and attaches it.
    WouldAttach,
    /// Attached as a child of the item.
    Attached,
    /// No open-access PDF is known, or no candidate URL served a PDF.
    NoneFound,
    /// The lookup or the upload failed; the item's own result stands.
    Failed,
}

/// The PDF part of a result.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct PdfReport {
    pub(crate) status: PdfStatus,
    /// Which version the PDF is (`would_attach`, `attached`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<PdfVersion>,
    /// Where it is (or would be) downloaded from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    /// The attachment item (`attached`, `present`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

impl PdfReport {
    fn new(status: PdfStatus) -> Self {
        Self {
            status,
            version: None,
            url: None,
            key: None,
            message: None,
        }
    }

    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    fn at(mut self, candidate: &Candidate) -> Self {
        self.version = Some(candidate.version);
        self.url = Some(candidate.url.clone());
        self
    }
}

/// The PDF plan of one work: the report a preview gives and what a write would try.
#[derive(Debug, Clone)]
struct PdfPlan {
    report: PdfReport,
    candidates: Vec<Candidate>,
    /// The DOI whose open-access lookup the plan used.
    doi: Option<String>,
}

impl PdfPlan {
    fn done(report: PdfReport) -> Self {
        Self {
            report,
            candidates: Vec::new(),
            doi: None,
        }
    }
}

/// Finds the PDF candidates of the work with `identifiers` (one resolver request, or none when
/// cached).
async fn plan_pdf(pdfs: &PdfFinder, identifiers: &[Identifier], refresh: bool) -> PdfPlan {
    let (doi, arxiv) = pdf::sources(identifiers);
    if doi.is_none() && arxiv.is_none() {
        return PdfPlan::done(
            PdfReport::new(PdfStatus::NoneFound).with_message("no DOI or arXiv ID to find an open-access PDF by"),
        );
    }
    let mut entries = Vec::new();
    let mut problem = None;
    if let Some(doi) = &doi {
        match pdfs.resolve(doi, refresh).await {
            Ok(found) => entries = found,
            Err(error) => problem = Some(error.to_string()),
        }
    }
    let candidates = pdf::candidates(&entries, arxiv.as_deref());
    let report = match (candidates.first(), problem) {
        (Some(first), problem) => {
            let report = PdfReport::new(PdfStatus::WouldAttach).at(first);
            match problem {
                Some(problem) => report.with_message(problem),
                None => report,
            }
        }
        (None, Some(problem)) => PdfReport::new(PdfStatus::Failed).with_message(problem),
        (None, None) => PdfReport::new(PdfStatus::NoneFound).with_message("no open-access PDF is known"),
    };
    PdfPlan {
        report,
        candidates,
        doi,
    }
}

/// Downloads the first candidate that is a PDF and attaches it to `parent`.
async fn attach_pdf(
    writer: &Writer<'_>,
    pdfs: &PdfFinder,
    parent: &str,
    title: Option<&str>,
    plan: &PdfPlan,
) -> PdfReport {
    if plan.report.status != PdfStatus::WouldAttach {
        return plan.report.clone();
    }
    let mut tried = Vec::new();
    for candidate in &plan.candidates {
        let bytes = match pdfs.download(&candidate.url).await {
            Ok(bytes) => bytes,
            Err(reason) => {
                tried.push(format!("{} ({reason})", candidate.url));
                continue;
            }
        };
        let file_name = pdf::file_name(title, &candidate.url);
        let file = PdfFile {
            parent,
            url: &candidate.url,
            version: candidate.version,
            file_name: &file_name,
            bytes: &bytes,
        };
        return match writer.attach_pdf(&file).await {
            Ok(key) => {
                if let Some(doi) = &plan.doi {
                    pdfs.consumed(doi).await;
                }
                PdfReport {
                    key: Some(key),
                    ..PdfReport::new(PdfStatus::Attached).at(candidate)
                }
            }
            Err(error) => PdfReport::new(PdfStatus::Failed).at(candidate).with_message(upload_failure(&error)),
        };
    }
    PdfReport::new(PdfStatus::NoneFound).with_message(format!("no candidate served a PDF: {}", tried.join("; ")))
}

fn upload_failure(error: &WriteError) -> String {
    match error {
        WriteError::Api {
            status: 413,
            ..
        } => "the zotero.org file storage quota is exhausted (HTTP 413); the PDF was not attached".to_owned(),
        other => format!("attaching the PDF failed: {other}"),
    }
}

/// The child PDF attachment of `key`, if any (stored or linked; not a link to a web page).
async fn pdf_child(read: &SelectedReadService<'_>, key: &str) -> Result<Option<String>, ReadError> {
    let children = read.attachment_children(key).await?.data;
    Ok(children.into_iter().find_map(|child| {
        let data = serde_json::to_value(&child.data).ok()?;
        let text = |field: &str| data.get(field).and_then(Value::as_str).unwrap_or_default().to_owned();
        (text("itemType") == "attachment"
            && text("contentType") == "application/pdf"
            && text("linkMode") != "linked_url")
            .then_some(child.key)
    }))
}

// =========================================================================
// Lookup and add
// =========================================================================

/// Status of one identifier of [`lookup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LookupStatus {
    /// Translated and not in the library; `add` would create it.
    Found,
    /// Created in the library.
    Added,
    /// The library already holds an item with this identifier; nothing was created.
    Duplicate,
    /// The translation server found no metadata.
    NotFound,
    /// Not a recognised DOI, ISBN, PMID or arXiv ID; nothing was sent.
    Invalid,
    /// The lookup, the duplicate check or the write failed.
    Failed,
}

/// The result for one requested identifier.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct LookupResult {
    /// The identifier as given.
    pub(crate) identifier: String,
    /// The recognised identifier, e.g. `doi:10.2307/4486062`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) normalized: Option<String>,
    pub(crate) status: LookupStatus,
    /// The created item (`added`) or the existing one (`duplicate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    /// The library version after the create (`added`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<i64>,
    /// The library item data that is (or would be) created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) item: Option<Value>,
    /// Child notes the server returned (for example the arXiv comment); never created.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) notes: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) warnings: Vec<String>,
    /// Why the status is `invalid`, `not_found` or `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
    /// The open-access PDF (`found`: would attach; `added`: attached or not).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pdf: Option<PdfReport>,
    #[serde(skip)]
    pdf_plan: Option<PdfPlan>,
}

impl LookupResult {
    fn new(identifier: &str, normalized: Option<&Identifier>, status: LookupStatus) -> Self {
        Self {
            identifier: identifier.to_owned(),
            normalized: normalized.map(ToString::to_string),
            status,
            key: None,
            version: None,
            item: None,
            notes: Vec::new(),
            warnings: Vec::new(),
            message: None,
            pdf: None,
            pdf_plan: None,
        }
    }

    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Whether the identifier did not end as requested (for exit codes and partial failures).
    pub(crate) fn is_failure(&self) -> bool {
        matches!(self.status, LookupStatus::Invalid | LookupStatus::NotFound | LookupStatus::Failed)
    }
}

/// What [`lookup`] is asked to do.
#[derive(Debug, Clone, Default)]
pub(crate) struct LookupRequest {
    pub(crate) identifiers: Vec<String>,
    /// Create the items that are not in the library.
    pub(crate) add: bool,
    /// Create even when the library already has the identifier.
    pub(crate) allow_duplicate: bool,
    /// Collection keys every created item joins.
    pub(crate) collections: Vec<String>,
    /// Tags every created item gets.
    pub(crate) tags: Vec<String>,
    /// Ask the translation server even when the cache has an answer.
    pub(crate) refresh: bool,
    /// The collection scope of `laboro mcp --scope`: a duplicate outside it is reported without
    /// its key.
    pub(crate) scope: Option<Arc<ScopeSet>>,
}

/// A library item as the operations need it.
#[derive(Debug, Clone)]
struct LibraryItem {
    key: String,
    version: i64,
    data: Value,
}

impl LibraryItem {
    fn from_parent(parent: ResolvedParentItem) -> Self {
        Self {
            key: parent.key,
            version: parent.version,
            data: parent.data,
        }
    }

    fn from_item(item: &types::Item) -> Self {
        Self {
            key: item.key.clone(),
            version: item.version,
            data: serde_json::to_value(&item.data).unwrap_or(Value::Null),
        }
    }

    fn item_type(&self) -> &str {
        self.data.get("itemType").and_then(Value::as_str).unwrap_or_default()
    }

    fn title(&self) -> Option<String> {
        self.data.get("title").and_then(Value::as_str).map(str::to_owned)
    }

    fn is_regular(&self) -> bool {
        !NOT_REGULAR.contains(&self.item_type())
    }
}

/// Translates one identifier into library item data. `Err((true, _))` means not found.
async fn translate(
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    identifier: &Identifier,
    refresh: bool,
) -> Result<Translation, (bool, String)> {
    match translator.search(identifier, refresh).await {
        Ok(items) => convert(&items, catalog).map_err(|error| (false, error.to_string())),
        Err(TranslatorError::NotFound(message)) => Err((true, message)),
        Err(error) => Err((false, error.to_string())),
    }
}

/// The library items (regular, not trashed) that carry any of `identifiers`.
///
/// Searches the library for each identifier's text (`qmode=everything`, attachments excluded, so
/// identifier fields and `extra` match) and for the title (`titleCreatorYear`, which finds items
/// whose identifier is stored in another form), then keeps the candidates that carry an identifier
/// of the same work: a few small searches instead of a listing of the whole library.
async fn library_matches(
    read: &SelectedReadService<'_>,
    identifiers: &[Identifier],
    title: Option<&str>,
) -> Result<Vec<LibraryItem>, ReadError> {
    let not_attachments = ["-attachment".to_owned()];
    let mut searches: Vec<(String, &str)> = Vec::new();
    for identifier in identifiers {
        let text = identifier.search_text().to_owned();
        if !searches.iter().any(|(existing, _)| *existing == text) {
            searches.push((text, "everything"));
        }
    }
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        searches.push((title.to_owned(), "titleCreatorYear"));
    }
    let mut matches: Vec<LibraryItem> = Vec::new();
    for (query, qmode) in &searches {
        let params = SearchParams {
            query,
            qmode: Some(qmode),
            collection_key: None,
            tags_all: &[],
            tags_any: &[],
            item_types: &not_attachments,
            include_trashed: false,
            sort_field: None,
            sort_direction: None,
            limit: Some(SEARCH_LIMIT),
            offset: 0,
        };
        for item in read.search_items_advanced(&params).await?.data {
            let candidate = LibraryItem::from_item(&item);
            if candidate.is_regular()
                && carries_any(&candidate.data, identifiers)
                && !matches.iter().any(|known| known.key == candidate.key)
            {
                matches.push(candidate);
            }
        }
    }
    Ok(matches)
}

/// The identifiers a translation and its request share, for duplicate checks.
fn work_identifiers(requested: &Identifier, translation: &Translation) -> Vec<Identifier> {
    let mut identifiers = vec![requested.clone()];
    for own in identifiers_of(&Value::Object(translation.item.clone())) {
        if !identifiers.contains(&own) {
            identifiers.push(own);
        }
    }
    identifiers
}

fn translation_title(translation: &Translation) -> Option<&str> {
    translation.item.get("title").and_then(Value::as_str)
}

/// One translated identifier of [`lookup`] with its duplicate check.
struct Looked {
    translation: Translation,
    duplicates: Result<Duplicates, String>,
}

/// The library items that carry an identifier: the keys of those in scope, and whether any is
/// outside it.
struct Duplicates {
    keys: Vec<String>,
    outside: bool,
}

impl Duplicates {
    fn new(items: Vec<LibraryItem>, scope: Option<&ScopeSet>) -> Self {
        let (keys, outside): (Vec<_>, Vec<_>) =
            items.into_iter().partition(|item| scope.is_none_or(|scope| scope.holds_data(&item.data)));
        Self {
            keys: keys.into_iter().map(|item| item.key).collect(),
            outside: !outside.is_empty(),
        }
    }
}

/// Looks up identifiers and, with `add`, creates the new items (see the module documentation).
pub(crate) async fn lookup(
    zotero: &ZoteroDriver,
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    request: &LookupRequest,
    progress: &(dyn Fn(Phase) + Sync),
) -> Result<Report<LookupResult>, OperationError> {
    let read = zotero.read_service()?;
    if request.add {
        // Fail before any lookup when nothing could take the writes.
        zotero.dry_run_write_service()?;
    }
    let mut results = Vec::with_capacity(request.identifiers.len());
    let mut warnings = Vec::new();
    let mut pending: Vec<(usize, Identifier)> = Vec::new();
    for input in &request.identifiers {
        let Some(identifier) = Identifier::parse(input) else {
            results.push(
                LookupResult::new(input, None, LookupStatus::Invalid)
                    .with_message("not a recognised DOI, ISBN, PMID or arXiv ID"),
            );
            continue;
        };
        if let Some((_, first)) = pending.iter().find(|(_, known)| known.same_work(&identifier)) {
            warnings.push(format!("{input} repeats {first}; it is looked up once"));
            continue;
        }
        pending.push((results.len(), identifier.clone()));
        results.push(LookupResult::new(input, Some(&identifier), LookupStatus::Found));
    }

    let total = pending.len();
    progress(Phase::LookingUp {
        done: 0,
        total,
    });
    let read = &read;
    let mut lookups = futures::stream::iter(pending.into_iter().enumerate())
        .map(|(slot, (index, identifier))| async move {
            progress(Phase::Looking {
                slot,
                identifier: &identifier.to_string(),
            });
            let looked = match translate(translator, catalog, &identifier, request.refresh).await {
                Ok(translation) => {
                    let identifiers = work_identifiers(&identifier, &translation);
                    let duplicates = library_matches(read, &identifiers, translation_title(&translation))
                        .await
                        .map(|items| Duplicates::new(items, request.scope.as_deref()))
                        .map_err(|error| format!("checking the library for duplicates failed: {error}"));
                    Ok(Looked {
                        translation,
                        duplicates,
                    })
                }
                Err(error) => Err(error),
            };
            progress(Phase::Looked {
                slot,
                found: looked.as_ref().is_ok_and(|looked| looked.duplicates.is_ok()),
            });
            (index, identifier, looked)
        })
        .buffered(translator.concurrency().max(1));
    let mut done = 0;
    let mut to_create: Vec<(usize, Identifier, Value)> = Vec::new();
    let mut pdf_works: Vec<(usize, Vec<Identifier>)> = Vec::new();
    while let Some((index, identifier, looked)) = lookups.next().await {
        done += 1;
        progress(Phase::LookingUp {
            done,
            total,
        });
        let result = &mut results[index];
        let looked = match looked {
            Ok(looked) => looked,
            Err((not_found, message)) => {
                result.status = if not_found {
                    LookupStatus::NotFound
                } else {
                    LookupStatus::Failed
                };
                result.message = Some(message);
                continue;
            }
        };
        let item = placed(&looked.translation.item, &request.collections, &request.tags);
        result.item = Some(item.clone());
        result.warnings = looked.translation.warnings.clone();
        let identifiers = work_identifiers(&identifier, &looked.translation);
        result.notes = looked.translation.notes;
        match looked.duplicates {
            Err(message) => {
                result.status = LookupStatus::Failed;
                result.message = Some(message);
            }
            Ok(Duplicates {
                keys,
                outside,
            }) if (!keys.is_empty() || outside) && !request.allow_duplicate => {
                result.status = LookupStatus::Duplicate;
                result.key = keys.first().cloned();
                if keys.is_empty() {
                    result.message = Some(OUTSIDE.to_owned());
                }
                if keys.len() > 1 {
                    result.warnings.push(format!("the library holds it more than once: {}", keys.join(", ")));
                }
            }
            Ok(Duplicates {
                keys,
                outside,
            }) => {
                if !keys.is_empty() {
                    result.warnings.push(format!("created although the library holds it: {}", keys.join(", ")));
                }
                if outside {
                    result.warnings.push(format!("created although {OUTSIDE}"));
                }
                pdf_works.push((index, identifiers));
                if request.add {
                    to_create.push((index, identifier, item));
                }
            }
        }
    }
    drop(lookups);

    // The PDF each new item would get (a resolver request per DOI unless cached; no download).
    let pdf_total = pdf_works.len();
    progress(Phase::FindingPdfs {
        done: 0,
        total: pdf_total,
    });
    let mut plans =
        futures::stream::iter(pdf_works)
            .map(|(index, identifiers)| async move {
                (index, plan_pdf(translator.pdfs(), &identifiers, request.refresh).await)
            })
            .buffered(translator.concurrency().max(1));
    let mut planned = 0;
    while let Some((index, plan)) = plans.next().await {
        planned += 1;
        progress(Phase::FindingPdfs {
            done: planned,
            total: pdf_total,
        });
        results[index].pdf = Some(plan.report.clone());
        results[index].pdf_plan = Some(plan);
    }
    drop(plans);

    let mut written = None;
    if !to_create.is_empty() {
        let writer = open_writer(zotero, &mut warnings, progress).await?;
        let version = create(&writer, translator, to_create, &mut results, progress).await;
        attach_new_pdfs(&writer, translator.pdfs(), &mut results, progress).await;
        written = Some((writer.source(), version));
    }
    for result in &mut results {
        if result.status != LookupStatus::Found && result.status != LookupStatus::Added {
            result.pdf = None;
        }
    }
    Ok(Report {
        results,
        source: written.map_or(read.source_label(), |(source, _)| source),
        version: written.and_then(|(_, version)| version),
        warnings,
    })
}

/// Why a duplicate outside the scope has no key.
const OUTSIDE: &str = "the library holds it outside the scope";

/// The item to create: the translation plus the requested collections and tags.
fn placed(item: &Map<String, Value>, collections: &[String], tags: &[String]) -> Value {
    let mut item = item.clone();
    if !collections.is_empty() {
        item.insert("collections".to_owned(), collections.iter().cloned().map(Value::String).collect());
    }
    if !tags.is_empty() {
        let mut all = item.get("tags").and_then(Value::as_array).cloned().unwrap_or_default();
        for tag in tags {
            if !all.iter().any(|existing| existing.get("tag").and_then(Value::as_str) == Some(tag)) {
                all.push(serde_json::json!({"tag": tag}));
            }
        }
        item.insert("tags".to_owned(), Value::Array(all));
    }
    Value::Object(item)
}

/// Creates the queued items in batches of at most 50; returns the highest library version.
async fn create(
    writer: &Writer<'_>,
    translator: &TranslatorClient,
    queued: Vec<(usize, Identifier, Value)>,
    results: &mut [LookupResult],
    progress: &(dyn Fn(Phase) + Sync),
) -> Option<i64> {
    let total = queued.len();
    let mut version = None;
    let mut done = 0;
    for batch in queued.chunks(MAX_WRITE_OBJECTS) {
        progress(Phase::Writing {
            done,
            total,
        });
        done += batch.len();
        let items: Vec<Value> = batch.iter().map(|(_, _, item)| item.clone()).collect();
        match writer.create_items(&items).await {
            Ok(outcomes) => {
                for ((index, identifier, _), outcome) in batch.iter().zip(outcomes) {
                    let result = &mut results[*index];
                    match outcome {
                        Ok(written) => {
                            translator.consumed(identifier).await;
                            result.status = LookupStatus::Added;
                            result.key = Some(written.item_key);
                            result.version = Some(written.new_version);
                            version = version.max(Some(written.new_version));
                        }
                        Err(error) => {
                            result.status = LookupStatus::Failed;
                            result.message = Some(error.to_string());
                        }
                    }
                }
            }
            Err(error) => {
                for (index, _, _) in batch {
                    results[*index].status = LookupStatus::Failed;
                    results[*index].message = Some(error.to_string());
                }
            }
        }
    }
    version
}

/// Attaches the planned PDF to every created item; a PDF failure leaves the item as created.
async fn attach_new_pdfs(
    writer: &Writer<'_>,
    pdfs: &PdfFinder,
    results: &mut [LookupResult],
    progress: &(dyn Fn(Phase) + Sync),
) {
    let total = results.iter().filter(|result| result.status == LookupStatus::Added).count();
    let added = results.iter_mut().filter(|result| result.status == LookupStatus::Added);
    for (done, result) in added.enumerate() {
        progress(Phase::AttachingPdfs {
            done,
            total,
        });
        let (Some(key), Some(plan)) = (result.key.clone(), result.pdf_plan.take()) else {
            continue;
        };
        let title = result.item.as_ref().and_then(|item| item.get("title")).and_then(Value::as_str).map(str::to_owned);
        result.pdf = Some(attach_pdf(writer, pdfs, &key, title.as_deref(), &plan).await);
    }
}

// =========================================================================
// Enrich
// =========================================================================

/// Status of one item of [`enrich`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EnrichStatus {
    /// Empty fields were filled (written).
    Filled,
    /// Empty fields would be filled; `apply` writes them.
    WouldFill,
    /// Nothing to fill (there may still be `conflicts`).
    Unchanged,
    /// Not enriched: no identifier, not a regular item, or no metadata found.
    Skipped,
    /// The identifier is not in the library (add it with `zotero_lookup_identifier`).
    NotInLibrary,
    /// The item changed since it was read (HTTP 412); nothing was written, read it again and retry.
    Conflict,
    /// Reading, translating or writing failed.
    Failed,
    /// Declined in an interactive review; nothing was written.
    Declined,
}

/// The result for one selected item or identifier.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct EnrichResult {
    /// The library item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    /// The item selector or identifier as given, when the caller named one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) selector: Option<String>,
    /// The identifier used, e.g. `doi:10.2307/4486062`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) identifier: Option<String>,
    pub(crate) status: EnrichStatus,
    /// Fields that were (`filled`) or would be (`would_fill`) filled, with their new values.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub(crate) filled: Map<String, Value>,
    /// Fields whose value differs from the translation; they keep their current value.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) conflicts: Vec<FieldConflict>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) warnings: Vec<String>,
    /// Why the status is `skipped`, `not_in_library`, `conflict` or `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
    /// The item version after the write (`filled`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<i64>,
    /// The item's PDF: `present`, or what was (would be) attached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pdf: Option<PdfReport>,
    /// The version the item was read at; the patch is conditional on it.
    #[serde(skip)]
    read_version: Option<i64>,
    /// The identifier whose translation the plan used.
    #[serde(skip)]
    used: Option<Identifier>,
    /// The translated item data the plan merged, to plan again against a fresh read.
    #[serde(skip)]
    translated: Option<Map<String, Value>>,
    /// The identifiers of the work, for its PDF.
    #[serde(skip)]
    work: Vec<Identifier>,
    #[serde(skip)]
    pdf_plan: Option<PdfPlan>,
}

impl EnrichResult {
    pub(crate) fn new(status: EnrichStatus) -> Self {
        Self {
            key: None,
            title: None,
            selector: None,
            identifier: None,
            status,
            filled: Map::new(),
            conflicts: Vec::new(),
            warnings: Vec::new(),
            message: None,
            version: None,
            pdf: None,
            read_version: None,
            used: None,
            translated: None,
            work: Vec::new(),
            pdf_plan: None,
        }
    }

    fn for_item(item: &LibraryItem, selector: Option<&str>, status: EnrichStatus) -> Self {
        Self {
            key: Some(item.key.clone()),
            title: item.title(),
            selector: selector.map(str::to_owned),
            ..Self::new(status)
        }
    }

    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Whether the item did not end as requested (for exit codes and partial failures).
    pub(crate) fn is_failure(&self) -> bool {
        matches!(self.status, EnrichStatus::NotInLibrary | EnrichStatus::Conflict | EnrichStatus::Failed)
    }

    /// Whether `apply` would write anything: fields to fill or a PDF to attach.
    fn writes(&self) -> bool {
        self.status == EnrichStatus::WouldFill || self.pdf_planned()
    }

    fn pdf_planned(&self) -> bool {
        self.pdf.as_ref().is_some_and(|pdf| pdf.status == PdfStatus::WouldAttach)
    }
}

/// What a review chose to write of one item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    /// Empty fields to fill.
    pub(crate) fills: Vec<String>,
    /// Conflicting fields to overwrite with the translated value.
    pub(crate) overwrites: Vec<String>,
    /// Attach the planned PDF.
    pub(crate) pdf: bool,
}

impl Selection {
    /// Every fill and the PDF, no overwrite: what `apply` writes without a review.
    pub(crate) fn planned(result: &EnrichResult) -> Self {
        Self {
            fills: result.filled.keys().cloned().collect(),
            overwrites: Vec::new(),
            pdf: result.pdf_planned(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.fills.is_empty() && self.overwrites.is_empty() && !self.pdf
    }

    /// The patch body: the selected fills and overwrites the plan of `result` still has (a field
    /// chosen for an overwrite is also written when it became empty).
    fn patch(&self, result: &EnrichResult) -> Map<String, Value> {
        let mut patch: Map<String, Value> = result
            .filled
            .iter()
            .filter(|(field, _)| self.fills.contains(field) || self.overwrites.contains(field))
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect();
        for conflict in result.conflicts.iter().filter(|conflict| self.overwrites.contains(&conflict.field)) {
            patch.insert(conflict.field.clone(), conflict.overwrite.clone());
        }
        patch
    }
}

/// A review's answer for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Write the selection.
    Apply(Selection),
    /// Write nothing of this item (`declined`).
    Skip,
    /// Write nothing more: this and every remaining item are `declined`.
    Stop,
}

/// A review of each item before `apply` writes it (the CLI's `item enrich --interactive`).
pub(crate) struct Review<'a> {
    /// Decides what to write of an item, given its plan and how many items are left to review,
    /// itself included.
    pub(crate) decide: &'a (dyn Fn(&EnrichResult, usize) -> Decision + Sync),
    /// Called with an item's result once it is written or skipped.
    pub(crate) done: &'a (dyn Fn(&EnrichResult) + Sync),
}

/// One explicitly selected item: a library item, an identifier, or both (the identifier then
/// overrides the item's own).
#[derive(Debug, Clone)]
pub(crate) struct EnrichTarget {
    pub(crate) item: Option<ItemSelector>,
    pub(crate) identifier: Option<String>,
    /// How the caller named it, echoed in the result.
    pub(crate) label: String,
}

/// What [`enrich`] is asked to do.
#[derive(Debug, Clone, Default)]
pub(crate) struct EnrichRequest {
    pub(crate) targets: Vec<EnrichTarget>,
    /// Exactly named collections; their regular items and those of their subcollections.
    pub(crate) collections: Vec<String>,
    /// Every regular top-level item.
    pub(crate) all: bool,
    /// Write the fills.
    pub(crate) apply: bool,
    /// Ask the translation server even when the cache has an answer.
    pub(crate) refresh: bool,
    /// The collection scope of `laboro mcp --scope`: items outside it are not found.
    pub(crate) scope: Option<Arc<ScopeSet>>,
}

/// A selection entry on its way through [`enrich`].
enum Entry {
    Done(Box<EnrichResult>),
    /// An identifier to find in the library once it is translated.
    Find {
        label: String,
        identifier: Identifier,
    },
    Item {
        item: LibraryItem,
        label: Option<String>,
        identifier: Identifier,
        warnings: Vec<String>,
    },
}

impl Entry {
    fn done(result: EnrichResult) -> Self {
        Self::Done(Box::new(result))
    }
}

/// An item's identifier: the explicit one, else the first the item carries (D5).
fn item_entry(item: LibraryItem, label: Option<String>, explicit: Option<&str>) -> Entry {
    let identifier = match explicit {
        Some(text) => Identifier::parse(text).ok_or("not a recognised DOI, ISBN, PMID or arXiv ID"),
        None => identifiers_of(&item.data).into_iter().next().ok_or("no identifier"),
    };
    match identifier {
        Ok(identifier) => Entry::Item {
            item,
            label,
            identifier,
            warnings: Vec::new(),
        },
        Err(reason) => {
            Entry::done(EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped).with_message(reason))
        }
    }
}

/// Resolves the selection into entries, in order, without repeating an item.
async fn select(zotero: &ZoteroDriver, request: &EnrichRequest) -> Result<Vec<Entry>, OperationError> {
    let mut entries = Vec::new();
    for target in &request.targets {
        let label = Some(target.label.clone());
        let Some(selector) = &target.item else {
            let entry = match target.identifier.as_deref().and_then(Identifier::parse) {
                Some(identifier) => Entry::Find {
                    label: target.label.clone(),
                    identifier,
                },
                None => Entry::done(EnrichResult {
                    selector: label,
                    ..EnrichResult::new(EnrichStatus::Skipped)
                        .with_message("not a recognised DOI, ISBN, PMID or arXiv ID")
                }),
            };
            entries.push(entry);
            continue;
        };
        let outside =
            |parent: &ResolvedParentItem| request.scope.as_ref().is_some_and(|scope| !scope.holds_data(&parent.data));
        let entry = match zotero.resolve_parent(selector).await {
            Ok(parent) if outside(&parent) => Entry::done(EnrichResult {
                selector: label,
                ..EnrichResult::new(EnrichStatus::Failed).with_message("no item matches")
            }),
            Ok(parent) if parent.selected_attachment_key.is_some() => {
                let item = LibraryItem::from_parent(parent);
                Entry::done(
                    EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped)
                        .with_message("attachments are not enriched"),
                )
            }
            Ok(parent) => {
                let item = LibraryItem::from_parent(parent);
                if item.is_regular() {
                    item_entry(item, label, target.identifier.as_deref())
                } else {
                    Entry::done(
                        EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped)
                            .with_message(format!("a {} is not enriched", item.item_type())),
                    )
                }
            }
            Err(IndexingSourceError::ParentNotFound) => Entry::done(EnrichResult {
                selector: label,
                ..EnrichResult::new(EnrichStatus::Failed).with_message("no item matches")
            }),
            Err(error) => Entry::done(EnrichResult {
                selector: label,
                ..EnrichResult::new(EnrichStatus::Failed).with_message(error.to_string())
            }),
        };
        entries.push(entry);
    }
    let mut bulk = Vec::new();
    if request.all {
        bulk.extend(zotero.all_parents().await?);
    } else {
        for name in &request.collections {
            bulk.extend(zotero.collection_parents(name).await?);
        }
    }
    // A selection by collection or `--all` takes regular top-level items only.
    for parent in bulk.into_iter().filter(|parent| parent.selected_attachment_key.is_none()) {
        let item = LibraryItem::from_parent(parent);
        if item.is_regular() {
            entries.push(item_entry(item, None, None));
        }
    }
    let mut seen = Vec::new();
    entries.retain(|entry| match entry {
        Entry::Item {
            item,
            ..
        } => {
            let first = !seen.contains(&item.key);
            seen.push(item.key.clone());
            first
        }
        _ => true,
    });
    Ok(entries)
}

/// Enriches the selected items (see the module documentation).
pub(crate) async fn enrich(
    zotero: &ZoteroDriver,
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    request: &EnrichRequest,
    review: Option<&Review<'_>>,
    progress: &(dyn Fn(Phase) + Sync),
) -> Result<Report<EnrichResult>, OperationError> {
    let read = zotero.read_service()?;
    if request.apply {
        // Fail before any lookup when nothing could take the writes.
        zotero.dry_run_write_service()?;
    }
    progress(Phase::ReadingItems);
    let mut entries = select(zotero, request).await?;

    // Translate every distinct identifier once.
    let mut identifiers: Vec<Identifier> = Vec::new();
    for entry in &entries {
        if let Entry::Item {
            identifier,
            ..
        }
        | Entry::Find {
            identifier,
            ..
        } = entry
            && !identifiers.contains(identifier)
        {
            identifiers.push(identifier.clone());
        }
    }
    let translations = translate_all(translator, catalog, identifiers, request.refresh, progress).await;

    // Find the library items of identifiers given without a key.
    let finds = entries.iter().filter(|entry| matches!(entry, Entry::Find { .. })).count();
    let mut found = 0;
    let mut keys: Vec<String> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Item {
                item,
                ..
            } => Some(item.key.clone()),
            _ => None,
        })
        .collect();
    for entry in &mut entries {
        let Entry::Find {
            label,
            identifier,
        } = entry
        else {
            continue;
        };
        progress(Phase::CheckingLibrary {
            done: found,
            total: finds,
        });
        found += 1;
        let scope = request.scope.as_deref();
        *entry = find(&read, scope, label, identifier, translations.get(identifier), &mut keys).await;
    }

    let mut results: Vec<EnrichResult> = entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Done(result) => *result,
            Entry::Find {
                label,
                ..
            } => EnrichResult {
                selector: Some(label),
                ..EnrichResult::new(EnrichStatus::Failed).with_message("the identifier was not resolved")
            },
            Entry::Item {
                item,
                label,
                identifier,
                warnings,
            } => {
                let mut result = planned(&item, label.as_deref(), &identifier, translations.get(&identifier), catalog);
                result.warnings.splice(0..0, warnings);
                result
            }
        })
        .collect();

    find_pdfs(&read, translator.pdfs(), &mut results, translator.concurrency(), request.refresh, progress).await;

    let mut warnings = Vec::new();
    let mut written = None;
    if request.apply && results.iter().any(EnrichResult::writes) {
        let writer = open_writer(zotero, &mut warnings, progress).await?;
        let version = apply(&writer, read.source_label(), translator, catalog, &mut results, review, progress).await;
        written = Some((writer.source(), version));
    }
    Ok(Report {
        results,
        source: written.map_or(read.source_label(), |(source, _)| source),
        version: written.and_then(|(_, version)| version),
        warnings,
    })
}

/// Checks every enriched item for a PDF child and plans one for those without.
async fn find_pdfs(
    read: &SelectedReadService<'_>,
    pdfs: &PdfFinder,
    results: &mut [EnrichResult],
    concurrency: usize,
    refresh: bool,
    progress: &(dyn Fn(Phase) + Sync),
) {
    let works: Vec<(usize, String, Vec<Identifier>)> = results
        .iter()
        .enumerate()
        .filter(|(_, result)| !result.work.is_empty())
        .filter_map(|(index, result)| Some((index, result.key.clone()?, result.work.clone())))
        .collect();
    let total = works.len();
    progress(Phase::FindingPdfs {
        done: 0,
        total,
    });
    let mut plans = futures::stream::iter(works)
        .map(|(index, key, work)| async move {
            let plan = match pdf_child(read, &key).await {
                Ok(Some(child)) => PdfPlan::done(PdfReport {
                    key: Some(child),
                    ..PdfReport::new(PdfStatus::Present)
                }),
                Ok(None) => plan_pdf(pdfs, &work, refresh).await,
                Err(error) => PdfPlan::done(
                    PdfReport::new(PdfStatus::Failed).with_message(format!("reading the attachments failed: {error}")),
                ),
            };
            (index, plan)
        })
        .buffered(concurrency.max(1));
    let mut done = 0;
    while let Some((index, plan)) = plans.next().await {
        done += 1;
        progress(Phase::FindingPdfs {
            done,
            total,
        });
        results[index].pdf = Some(plan.report.clone());
        results[index].pdf_plan = Some(plan);
    }
}

async fn translate_all(
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    identifiers: Vec<Identifier>,
    refresh: bool,
    progress: &(dyn Fn(Phase) + Sync),
) -> HashMap<Identifier, Result<Translation, (bool, String)>> {
    let total = identifiers.len();
    progress(Phase::LookingUp {
        done: 0,
        total,
    });
    let mut stream = futures::stream::iter(identifiers.into_iter().enumerate())
        .map(|(slot, identifier)| async move {
            progress(Phase::Looking {
                slot,
                identifier: &identifier.to_string(),
            });
            let translated = translate(translator, catalog, &identifier, refresh).await;
            progress(Phase::Looked {
                slot,
                found: translated.is_ok(),
            });
            (identifier, translated)
        })
        .buffered(translator.concurrency().max(1));
    let mut translations = HashMap::with_capacity(total);
    while let Some((identifier, translated)) = stream.next().await {
        translations.insert(identifier, translated);
        progress(Phase::LookingUp {
            done: translations.len(),
            total,
        });
    }
    translations
}

/// Resolves an identifier given without a key to the library item that carries it (D4).
async fn find(
    read: &SelectedReadService<'_>,
    scope: Option<&ScopeSet>,
    label: &str,
    identifier: &Identifier,
    translation: Option<&Result<Translation, (bool, String)>>,
    keys: &mut Vec<String>,
) -> Entry {
    let failed = |status: EnrichStatus, message: String| {
        Entry::done(EnrichResult {
            selector: Some(label.to_owned()),
            identifier: Some(identifier.to_string()),
            ..EnrichResult::new(status).with_message(message)
        })
    };
    let (identifiers, title) = match translation {
        Some(Ok(translation)) => (work_identifiers(identifier, translation), translation_title(translation)),
        _ => (vec![identifier.clone()], None),
    };
    let matches = match library_matches(read, &identifiers, title).await {
        Ok(matches) => matches,
        Err(error) => return failed(EnrichStatus::Failed, format!("searching the library failed: {error}")),
    };
    let mut matches = matches.into_iter().filter(|item| scope.is_none_or(|scope| scope.holds_data(&item.data)));
    let Some(item) = matches.next() else {
        return failed(EnrichStatus::NotInLibrary, "no library item carries this identifier".to_owned());
    };
    let others: Vec<String> = matches.map(|other| other.key).collect();
    if keys.contains(&item.key) {
        return Entry::done(
            EnrichResult::for_item(&item, Some(label), EnrichStatus::Skipped)
                .with_message("the item is already selected"),
        );
    }
    keys.push(item.key.clone());
    let mut entry = item_entry(item, Some(label.to_owned()), Some(identifier.value()));
    if let Entry::Item {
        warnings,
        ..
    } = &mut entry
        && !others.is_empty()
    {
        warnings.push(format!("other items carry it too: {}", others.join(", ")));
    }
    entry
}

/// Plans one item's enrichment.
fn planned(
    item: &LibraryItem,
    label: Option<&str>,
    identifier: &Identifier,
    translation: Option<&Result<Translation, (bool, String)>>,
    catalog: &ItemTypeCatalog,
) -> EnrichResult {
    let mut result = EnrichResult {
        identifier: Some(identifier.to_string()),
        ..EnrichResult::for_item(item, label, EnrichStatus::Unchanged)
    };
    result.work = identifiers_of(&item.data);
    if !result.work.contains(identifier) {
        result.work.insert(0, identifier.clone());
    }
    if let Some(Ok(translation)) = translation {
        for own in identifiers_of(&Value::Object(translation.item.clone())) {
            if !result.work.contains(&own) {
                result.work.push(own);
            }
        }
    }
    let translation = match translation {
        Some(Ok(translation)) => translation,
        Some(Err((true, message))) => {
            result.status = EnrichStatus::Skipped;
            result.message = Some(format!("the translation server found no metadata for {identifier}: {message}"));
            return result;
        }
        Some(Err((false, message))) => {
            result.status = EnrichStatus::Failed;
            result.message = Some(message.clone());
            return result;
        }
        None => {
            result.status = EnrichStatus::Failed;
            result.message = Some("the identifier was not looked up".to_owned());
            return result;
        }
    };
    let Some(fields) = catalog.item_type(item.item_type()) else {
        result.status = EnrichStatus::Failed;
        result.message = Some(format!("the Zotero schema has no item type `{}`", item.item_type()));
        return result;
    };
    let source = translation.item.get("itemType").and_then(Value::as_str).and_then(|name| catalog.item_type(name));
    let merge = plan(&item.data, &translation.item, fields, source);
    result.filled = merge.fills;
    result.conflicts = merge.conflicts;
    result.warnings.extend(merge.warnings);
    if !result.filled.is_empty() {
        result.status = EnrichStatus::WouldFill;
    }
    // A review may overwrite a conflict, so an item with conflicts keeps what a patch needs too.
    if !result.filled.is_empty() || !result.conflicts.is_empty() {
        result.read_version = Some(item.version);
        result.used = Some(identifier.clone());
        result.translated = Some(translation.item.clone());
    }
    result
}

/// Writes the planned items one at a time, each reviewed first when there is a review: its
/// selected fields, then its PDF. Returns the highest new item version.
async fn apply(
    writer: &Writer<'_>,
    read_source: &str,
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    results: &mut [EnrichResult],
    review: Option<&Review<'_>>,
    progress: &(dyn Fn(Phase) + Sync),
) -> Option<i64> {
    let total = results.iter().filter(|result| result.writes()).count();
    let mut version = None;
    let mut stopped = false;
    for (done, result) in results.iter_mut().filter(|result| result.writes()).enumerate() {
        if stopped {
            result.status = EnrichStatus::Declined;
            continue;
        }
        let selection = match review.map(|review| (review.decide)(result, total - done)) {
            None => None,
            Some(Decision::Apply(selection)) if !selection.is_empty() => Some(selection),
            Some(Decision::Apply(_) | Decision::Skip) => {
                result.status = EnrichStatus::Declined;
                if let Some(review) = review {
                    (review.done)(result);
                }
                continue;
            }
            Some(Decision::Stop) => {
                stopped = true;
                result.status = EnrichStatus::Declined;
                continue;
            }
        };
        progress(Phase::Writing {
            done,
            total,
        });
        let written = write_item(writer, read_source, translator, catalog, result, selection.as_ref()).await;
        version = version.max(written);
        if let Some(review) = review {
            (review.done)(result);
        }
    }
    version
}

/// Patches the selected fields of one item (without a selection: every planned fill), then
/// attaches its PDF unless the selection leaves it out; a PDF failure leaves the item's own
/// result as it is. Returns the new item version.
async fn write_item(
    writer: &Writer<'_>,
    read_source: &str,
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    result: &mut EnrichResult,
    selection: Option<&Selection>,
) -> Option<i64> {
    let version = patch_item(writer, read_source, translator, catalog, result, selection).await;
    if let (Some(key), Some(plan)) = (result.key.clone(), result.pdf_plan.take()) {
        if selection.is_none_or(|selection| selection.pdf) {
            result.pdf = Some(attach_pdf(writer, translator.pdfs(), &key, result.title.as_deref(), &plan).await);
        } else if let Some(pdf) = result.pdf.as_mut().filter(|pdf| pdf.status == PdfStatus::WouldAttach) {
            pdf.message = Some("not selected".to_owned());
        }
    }
    version
}

/// Patches the selected fields of `result`; the new item version, or `None` when nothing was
/// written.
///
/// When the writer is not the API the item was read from, the item is read again from the writer
/// and planned again, because versions of the two APIs are unrelated (D12); the selection then
/// applies to the fresh plan.
async fn patch_item(
    writer: &Writer<'_>,
    read_source: &str,
    translator: &TranslatorClient,
    catalog: &ItemTypeCatalog,
    result: &mut EnrichResult,
    selection: Option<&Selection>,
) -> Option<i64> {
    let wanted = selection.map_or(result.status == EnrichStatus::WouldFill, |selection| {
        !selection.fills.is_empty() || !selection.overwrites.is_empty()
    });
    let (true, Some(key), Some(mut expected)) = (wanted, result.key.clone(), result.read_version) else {
        if selection.is_some() {
            declined_fields(result);
        }
        return None;
    };
    if writer.source() != read_source {
        match replan(writer, catalog, &key, result).await {
            Ok(fresh) => expected = fresh,
            Err(message) => {
                result.status = EnrichStatus::Failed;
                result.message = Some(message);
                return None;
            }
        }
    }
    if let Some(selection) = selection {
        result.filled = selection.patch(result);
    }
    if result.filled.is_empty() {
        declined_fields(result);
        if writer.source() != read_source {
            result.message = Some(format!("the {} copy has nothing left to fill", writer.source()));
        }
        return None;
    }
    match writer.patch_item(&key, expected, &Value::Object(result.filled.clone())).await {
        Ok(written) => {
            if let Some(identifier) = &result.used {
                translator.consumed(identifier).await;
            }
            let filled = &result.filled;
            result.conflicts.retain(|conflict| !filled.contains_key(&conflict.field));
            result.status = EnrichStatus::Filled;
            result.version = Some(written.new_version);
            Some(written.new_version)
        }
        Err(WriteError::Conflict {
            server_version,
            ..
        }) => {
            result.status = EnrichStatus::Conflict;
            result.message = Some(format!(
                "the item changed since version {expected}{}; nothing was written, read it again and retry",
                server_version.map(|version| format!(" (now {version})")).unwrap_or_default()
            ));
            None
        }
        Err(error) => {
            result.status = EnrichStatus::Failed;
            result.message = Some(error.to_string());
            None
        }
    }
}

/// No field of `result` is written: its fills are dropped and a planned fill becomes `unchanged`.
fn declined_fields(result: &mut EnrichResult) {
    result.filled.clear();
    if result.status == EnrichStatus::WouldFill {
        result.status = EnrichStatus::Unchanged;
    }
}

/// Reads `key` from the writer's API and plans its fills and conflicts again; the version to
/// patch.
async fn replan(
    writer: &Writer<'_>,
    catalog: &ItemTypeCatalog,
    key: &str,
    result: &mut EnrichResult,
) -> Result<i64, String> {
    let Some(translated) = &result.translated else {
        return Err("the translation of the plan is missing".to_owned());
    };
    let (version, data) = writer
        .item(key)
        .await
        .map_err(|error| format!("reading the item from the {} failed: {error}", writer.library()))?
        .ok_or_else(|| {
            format!(
                "the item is not in the {}; check that [zotero].library_id (or ZOTERO_LIBRARY_ID) is the library Zotero syncs",
                writer.library()
            )
        })?;
    let item_type = data.get("itemType").and_then(Value::as_str).unwrap_or_default().to_owned();
    let fields =
        catalog.item_type(&item_type).ok_or_else(|| format!("the Zotero schema has no item type `{item_type}`"))?;
    let source = translated.get("itemType").and_then(Value::as_str).and_then(|name| catalog.item_type(name));
    let merge = plan(&data, translated, fields, source);
    result.filled = merge.fills;
    result.conflicts = merge.conflicts;
    Ok(version)
}
