//! The two translation operations shared by the MCP tools and the `laboro item` commands.
//!
//! [`lookup`] translates identifiers, checks the library for duplicates and, with `add`, creates
//! the new items through the web API in batches of at most 50. [`enrich`] resolves library items,
//! derives an identifier for each, translates it and plans the merge; with `apply` it patches the
//! filled fields with the item's version as `If-Unmodified-Since-Version`. Without `add`/`apply`
//! nothing is written and the result is the same per-item report the write would give
//! (`design.md` D7, D8).
//!
//! Reads go through the driver's selected read service (local-first); translations run
//! `[translator].concurrency` at a time and come from the translator cache when it has them
//! (D10). A write that succeeded drops the cache entry it used; `refresh` bypasses the cache.

use std::collections::HashMap;
use std::fmt;

use futures::StreamExt as _;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

use super::client::{TranslatorClient, TranslatorError};
use super::convert::{Translation, convert};
use super::identifier::{Identifier, carries_any, identifiers_of};
use super::merge::{FieldConflict, plan};
use crate::zotero::contracts::{ReadError, SearchParams, WriteError};
use crate::zotero::driver::{DriverError, SelectedReadService, SelectedWriteService, ZoteroDriver};
use crate::zotero::generated::zotero_web::types;
use crate::zotero::indexing::IndexingSource as _;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{ItemSelector, ResolvedParentItem};
use crate::zotero::item_schema::ItemTypeCatalog;
use crate::zotero::service::MAX_WRITE_OBJECTS;

/// Candidates read per library search; the exact identifier comparison decides.
const SEARCH_LIMIT: usize = 50;
/// Item types that are never added or enriched.
const NOT_REGULAR: [&str; 3] = ["attachment", "note", "annotation"];

/// What an operation is doing, for a spinner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    ReadingSchema,
    ReadingItems,
    LookingUp {
        done: usize,
        total: usize,
    },
    CheckingLibrary {
        done: usize,
        total: usize,
    },
    Writing {
        done: usize,
        total: usize,
    },
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadingSchema => f.write_str("reading the Zotero item schema"),
            Self::ReadingItems => f.write_str("reading the selected items"),
            Self::LookingUp {
                done,
                total,
            } => write!(f, "looking up identifiers {done}/{total}"),
            Self::CheckingLibrary {
                done,
                total,
            } => write!(f, "finding identifiers in the library {done}/{total}"),
            Self::Writing {
                done,
                total,
            } => write!(f, "writing items {done}/{total}"),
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
    /// `web-api` when anything was written, else the read backend (`local-api` or `web-api`).
    pub(crate) source: &'static str,
    /// The highest library or item version a write returned.
    pub(crate) version: Option<i64>,
    pub(crate) warnings: Vec<String>,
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
            version: parent.version.0,
            data: parent.data,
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
            collection_keys: &[],
            tags_all: &[],
            tags_any: &[],
            item_types: &not_attachments,
            include_trashed: false,
            sort_field: None,
            sort_direction: None,
            limit: Some(SEARCH_LIMIT),
            cursor: None,
        };
        for item in read.search_items_advanced(&params).await?.data {
            let data = serde_json::to_value(&item.data).unwrap_or(Value::Null);
            let candidate = LibraryItem {
                key: item.key.clone(),
                version: item.version,
                data,
            };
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
    duplicates: Result<Vec<String>, String>,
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
    let write = if request.add {
        Some(zotero.write_service()?)
    } else {
        None
    };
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
    let mut lookups = futures::stream::iter(pending)
        .map(|(index, identifier)| async move {
            let looked = match translate(translator, catalog, &identifier, request.refresh).await {
                Ok(translation) => {
                    let identifiers = work_identifiers(&identifier, &translation);
                    let duplicates = library_matches(read, &identifiers, translation_title(&translation))
                        .await
                        .map(|items| items.into_iter().map(|item| item.key).collect())
                        .map_err(|error| format!("checking the library for duplicates failed: {error}"));
                    Ok(Looked {
                        translation,
                        duplicates,
                    })
                }
                Err(error) => Err(error),
            };
            (index, identifier, looked)
        })
        .buffered(translator.concurrency().max(1));
    let mut done = 0;
    let mut to_create: Vec<(usize, Identifier, Value)> = Vec::new();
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
        result.notes = looked.translation.notes;
        result.warnings = looked.translation.warnings;
        match looked.duplicates {
            Err(message) => {
                result.status = LookupStatus::Failed;
                result.message = Some(message);
            }
            Ok(keys) if !keys.is_empty() && !request.allow_duplicate => {
                result.status = LookupStatus::Duplicate;
                result.key = keys.first().cloned();
                if keys.len() > 1 {
                    result.warnings.push(format!("the library holds it more than once: {}", keys.join(", ")));
                }
            }
            Ok(keys) => {
                if !keys.is_empty() {
                    result.warnings.push(format!("created although the library holds it: {}", keys.join(", ")));
                }
                if write.is_some() {
                    to_create.push((index, identifier, item));
                }
            }
        }
    }
    drop(lookups);

    let mut version = None;
    if let Some(write) = &write {
        version = create(write, translator, to_create, &mut results, progress).await;
    }
    Ok(Report {
        results,
        source: if version.is_some() {
            "web-api"
        } else {
            read.source_label()
        },
        version,
        warnings,
    })
}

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
    write: &SelectedWriteService<'_>,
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
        let mut indices = Vec::with_capacity(batch.len());
        let mut items = Vec::with_capacity(batch.len());
        for (index, identifier, item) in batch {
            match serde_json::from_value::<types::ItemData>(item.clone()) {
                Ok(data) => {
                    indices.push((*index, identifier));
                    items.push(data);
                }
                Err(error) => {
                    results[*index].status = LookupStatus::Failed;
                    results[*index].message = Some(format!("the translated item is not valid item data: {error}"));
                }
            }
        }
        done += batch.len();
        if items.is_empty() {
            continue;
        }
        match write.create_items(items).await {
            Ok(outcomes) => {
                for ((index, identifier), outcome) in indices.into_iter().zip(outcomes) {
                    let result = &mut results[index];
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
                for (index, _) in indices {
                    results[index].status = LookupStatus::Failed;
                    results[index].message = Some(error.to_string());
                }
            }
        }
    }
    version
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
    /// The version the item was read at; the patch is conditional on it.
    #[serde(skip)]
    read_version: Option<i64>,
    /// The identifier whose translation the plan used.
    #[serde(skip)]
    used: Option<Identifier>,
}

impl EnrichResult {
    fn new(status: EnrichStatus) -> Self {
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
            read_version: None,
            used: None,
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
}

/// A selection entry on its way through [`enrich`].
enum Entry {
    Done(EnrichResult),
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
            Entry::Done(EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped).with_message(reason))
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
                None => Entry::Done(EnrichResult {
                    selector: label,
                    ..EnrichResult::new(EnrichStatus::Skipped)
                        .with_message("not a recognised DOI, ISBN, PMID or arXiv ID")
                }),
            };
            entries.push(entry);
            continue;
        };
        let entry = match zotero.resolve_parent(selector).await {
            Ok(parent) if parent.selected_attachment_key.is_some() => {
                let item = LibraryItem::from_parent(parent);
                Entry::Done(
                    EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped)
                        .with_message("attachments are not enriched"),
                )
            }
            Ok(parent) => {
                let item = LibraryItem::from_parent(parent);
                if item.is_regular() {
                    item_entry(item, label, target.identifier.as_deref())
                } else {
                    Entry::Done(
                        EnrichResult::for_item(&item, label.as_deref(), EnrichStatus::Skipped)
                            .with_message(format!("a {} is not enriched", item.item_type())),
                    )
                }
            }
            Err(IndexingSourceError::ParentNotFound) => Entry::Done(EnrichResult {
                selector: label,
                ..EnrichResult::new(EnrichStatus::Failed).with_message("no item matches")
            }),
            Err(error) => Entry::Done(EnrichResult {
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
    progress: &(dyn Fn(Phase) + Sync),
) -> Result<Report<EnrichResult>, OperationError> {
    let read = zotero.read_service()?;
    let write = if request.apply {
        Some(zotero.write_service()?)
    } else {
        None
    };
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
        *entry = find(&read, label, identifier, translations.get(identifier), &mut keys).await;
    }

    let mut results: Vec<EnrichResult> = entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Done(result) => result,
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

    let mut version = None;
    if let Some(write) = &write {
        version = apply(write, translator, &mut results, progress).await;
    }
    Ok(Report {
        results,
        source: if version.is_some() {
            "web-api"
        } else {
            read.source_label()
        },
        version,
        warnings: Vec::new(),
    })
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
    let mut stream = futures::stream::iter(identifiers)
        .map(|identifier| async move {
            let translated = translate(translator, catalog, &identifier, refresh).await;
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
    label: &str,
    identifier: &Identifier,
    translation: Option<&Result<Translation, (bool, String)>>,
    keys: &mut Vec<String>,
) -> Entry {
    let failed = |status: EnrichStatus, message: String| {
        Entry::Done(EnrichResult {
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
    let mut matches = matches.into_iter();
    let Some(item) = matches.next() else {
        return failed(EnrichStatus::NotInLibrary, "no library item carries this identifier".to_owned());
    };
    let others: Vec<String> = matches.map(|other| other.key).collect();
    if keys.contains(&item.key) {
        return Entry::Done(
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
    let merge = plan(&item.data, &translation.item, fields);
    result.filled = merge.fills;
    result.conflicts = merge.conflicts;
    result.warnings.extend(merge.warnings);
    if !result.filled.is_empty() {
        result.status = EnrichStatus::WouldFill;
        result.read_version = Some(item.version);
        result.used = Some(identifier.clone());
    }
    result
}

/// Patches the planned fills one item at a time; returns the highest new item version.
async fn apply(
    write: &SelectedWriteService<'_>,
    translator: &TranslatorClient,
    results: &mut [EnrichResult],
    progress: &(dyn Fn(Phase) + Sync),
) -> Option<i64> {
    let total = results.iter().filter(|result| result.status == EnrichStatus::WouldFill).count();
    let mut version = None;
    let planned = results.iter_mut().filter(|result| result.status == EnrichStatus::WouldFill);
    for (done, result) in planned.enumerate() {
        progress(Phase::Writing {
            done,
            total,
        });
        let (Some(key), Some(expected)) = (result.key.clone(), result.read_version) else {
            continue;
        };
        let patch = match serde_json::from_value::<types::ItemPatch>(Value::Object(result.filled.clone())) {
            Ok(patch) => patch,
            Err(error) => {
                result.status = EnrichStatus::Failed;
                result.message = Some(format!("the planned fields are not a valid patch: {error}"));
                continue;
            }
        };
        match write.patch_item(&key, expected, patch).await {
            Ok(written) => {
                if let Some(identifier) = &result.used {
                    translator.consumed(identifier).await;
                }
                result.status = EnrichStatus::Filled;
                result.version = Some(written.new_version);
                version = version.max(Some(written.new_version));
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
            }
            Err(error) => {
                result.status = EnrichStatus::Failed;
                result.message = Some(error.to_string());
            }
        }
    }
    version
}
