//! A server limited to collections (`laboro mcp --scope`, `LABORO_MCP_SCOPE`).
//!
//! The reads ask [`ScopeSet`] what is in scope; this module holds what the tools share: the item
//! read that answers not found outside the scope, and the check of write operations, which files
//! new items and collections into the scope, keeps memberships outside it and fails a target
//! outside it as Zotero fails a missing one.

use std::sync::Arc;

use anyhow::Context as _;
use rmcp::ErrorData as McpError;
use serde_json::Value;

use crate::zotero::driver::SelectedReadService;
use crate::zotero::scope::{Scope, ScopeSet, not_found};
use crate::zotero::{AttachmentOperation, CollectionOperation, Item, ItemOperation, ReadError, WriteOutcome};
use crate::zotero::{WriteOutcomeStatus, contracts::VersionedResponse};

use super::summary::ItemSummary;
use super::tools::{ZoteroLibraryTools, map_read_error};

/// One operation as the scope lets it run, or the outcome that stops it.
pub(super) type Checked<Op> = Result<Op, Box<WriteOutcome>>;

impl ZoteroLibraryTools {
    /// Limits the server to the collections `selectors` name (keys or unique names) and their
    /// subcollections; an unknown or ambiguous name fails.
    pub(crate) async fn scoped(mut self, selectors: &[String]) -> anyhow::Result<Self> {
        let svc = self.read_service().map_err(|error| anyhow::anyhow!(error.message))?;
        let listed = svc.list_all_collections(false).await.context("cannot read the collections of the scope")?;
        let scope = Scope::resolve(selectors, &listed).context("invalid scope")?;
        self.scope = Some(scope);
        Ok(self)
    }

    /// The collections in scope now; `None` when the server is not scoped.
    pub(super) async fn scope_set(&self) -> Result<Option<Arc<ScopeSet>>, McpError> {
        let Some(scope) = &self.scope else {
            return Ok(None);
        };
        let svc = self.read_service()?;
        scope.set(&svc).await.map(Some).map_err(map_read_error)
    }

    /// The item `key`; outside the scope it is not found.
    pub(super) async fn scoped_item(
        &self,
        svc: &SelectedReadService<'_>,
        key: &str,
    ) -> Result<VersionedResponse<Item>, McpError> {
        match self.scope_set().await? {
            Some(set) => set.item(svc, key).await,
            None => svc.get_item(key).await,
        }
        .map_err(map_read_error)
    }

    /// Checks item operations against the scope, in order.
    pub(super) async fn check_items(
        &self,
        set: &ScopeSet,
        ops: Vec<ItemOperation>,
    ) -> Result<Vec<Checked<ItemOperation>>, McpError> {
        let svc = self.read_service()?;
        let check = WriteScope {
            svc: &svc,
            set,
        };
        let mut checked = Vec::with_capacity(ops.len());
        for op in ops {
            checked.push(check.item_operation(op).await);
        }
        Ok(checked)
    }

    /// Checks collection operations against the scope, in order.
    pub(super) fn check_collections(
        set: &ScopeSet,
        ops: Vec<CollectionOperation>,
    ) -> Vec<Checked<CollectionOperation>> {
        ops.into_iter().map(|op| collection_operation(set, op)).collect()
    }

    /// Checks attachment operations against the scope, in order.
    pub(super) async fn check_attachments(
        &self,
        set: &ScopeSet,
        ops: Vec<AttachmentOperation>,
    ) -> Result<Vec<Checked<AttachmentOperation>>, McpError> {
        let svc = self.read_service()?;
        let check = WriteScope {
            svc: &svc,
            set,
        };
        let mut checked = Vec::with_capacity(ops.len());
        for op in ops {
            checked.push(check.attachment_operation(op).await);
        }
        Ok(checked)
    }
}

/// Hides the collections outside the scope from an item's summary and fields.
pub(super) fn hide_outside(summary: &mut ItemSummary, set: &ScopeSet) {
    summary.collections.retain(|key| set.has_collection(key));
    if let Some(Value::Array(collections)) = summary.fields.as_mut().and_then(|fields| fields.get_mut("collections")) {
        collections.retain(|key| key.as_str().is_some_and(|key| set.has_collection(key)));
    }
}

/// Runs the checked operations one at a time, in order, as a batch runs them: with `atomic`, the
/// batch stops after the first error.
pub(super) async fn run_checked<Op, Fut>(
    checked: Vec<Checked<Op>>,
    atomic: bool,
    run: impl Fn(Op) -> Fut,
) -> Vec<WriteOutcome>
where
    Fut: Future<Output = Vec<WriteOutcome>>,
{
    let mut outcomes = Vec::with_capacity(checked.len());
    for op in checked {
        let ran = match op {
            Ok(op) => run(op).await,
            Err(outcome) => vec![*outcome],
        };
        let failed = ran.iter().any(|outcome| outcome.status == WriteOutcomeStatus::Error);
        outcomes.extend(ran);
        if atomic && failed {
            break;
        }
    }
    outcomes
}

/// Why a write would leave the scope.
fn refused(op: &str, key: &str, message: &str) -> Box<WriteOutcome> {
    Box::new(WriteOutcome::error(op, Some(key.to_owned()), message.to_owned()))
}

/// A target outside the scope, failed as Zotero fails a missing one.
fn missing(op: &str, key: &str, error: &ReadError) -> Box<WriteOutcome> {
    refused(op, key, &error.to_string())
}

/// The collection new objects are filed into.
fn first(op: &str, set: &ScopeSet) -> Checked<String> {
    set.first().map(str::to_owned).ok_or_else(|| refused(op, "", "no collection of the scope exists"))
}

/// The collection `key`, or not found outside the scope.
fn collection(op: &str, set: &ScopeSet, key: &str) -> Checked<()> {
    if set.has_collection(key) {
        Ok(())
    } else {
        Err(missing(op, key, &not_found()))
    }
}

/// The collections `named` (all in scope), else the first scoped collection.
pub(super) fn filed(op: &str, set: &ScopeSet, named: &[String]) -> Checked<Vec<String>> {
    if named.is_empty() {
        return first(op, set).map(|key| vec![key]);
    }
    for key in named {
        collection(op, set, key)?;
    }
    Ok(named.to_vec())
}

/// The collections item `key` ends with when the agent sets its in-scope ones to `wanted` (all in
/// scope): its `current` collections outside the scope stay. A standalone item keeps one in scope.
fn memberships(
    op: &str,
    set: &ScopeSet,
    key: &str,
    current: &[String],
    child: bool,
    wanted: &[String],
) -> Checked<Vec<String>> {
    for key in wanted {
        collection(op, set, key)?;
    }
    if wanted.is_empty() && !child {
        return Err(refused(op, key, "an item keeps at least one collection in scope"));
    }
    let mut kept: Vec<String> = current.iter().filter(|key| !set.has_collection(key)).cloned().collect();
    kept.extend(wanted.iter().cloned());
    Ok(kept)
}

/// The keys of a JSON string array.
fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// The item key a relation target names (`.../items/KEY`), if any.
fn related_item(target: &str) -> Option<&str> {
    target.rsplit_once("/items/").map(|(_, key)| key).filter(|key| !key.is_empty() && !key.contains('/'))
}

/// Checks write operations against the scope.
pub(super) struct WriteScope<'a> {
    pub(super) svc: &'a SelectedReadService<'a>,
    pub(super) set: &'a ScopeSet,
}

impl WriteScope<'_> {
    /// The item `key` when it is in scope.
    async fn item(&self, op: &str, key: &str) -> Checked<Item> {
        self.set.item(self.svc, key).await.map(|item| item.data).map_err(|error| missing(op, key, &error))
    }

    pub(super) async fn item_operation(&self, op: ItemOperation) -> Checked<ItemOperation> {
        match op {
            ItemOperation::CreateItem {
                mut item,
            } => {
                let name = "create_item";
                match item.get("parentItem").and_then(Value::as_str).filter(|parent| !parent.is_empty()) {
                    Some(parent) => {
                        self.item(name, parent).await?;
                    }
                    None => {
                        let collections = filed(name, self.set, &strings(item.get("collections")))?;
                        if let Some(fields) = item.as_object_mut() {
                            fields.insert("collections".to_owned(), collections.into());
                        }
                    }
                }
                Ok(ItemOperation::CreateItem {
                    item,
                })
            }
            ItemOperation::PatchItem {
                item_key,
                expected_version,
                mut changes,
            } => {
                let name = "patch_item";
                let item = self.item(name, &item_key).await?;
                let child = match changes.fields.get("parentItem") {
                    Some(Value::String(parent)) => {
                        self.item(name, parent).await?;
                        true
                    }
                    Some(_) => false,
                    None => item.data.parent_item.is_some(),
                };
                let wanted = match changes.fields.get("collections") {
                    Some(collections) => Some(strings(Some(collections))),
                    // A child made standalone is filed into the scope.
                    None if !child && item.data.parent_item.is_some() => Some(vec![first(name, self.set)?]),
                    None => None,
                };
                if let Some(wanted) = wanted {
                    let collections = memberships(name, self.set, &item_key, &item.data.collections, child, &wanted)?;
                    if let Some(fields) = changes.fields.as_object_mut() {
                        fields.insert("collections".to_owned(), collections.into());
                    }
                }
                Ok(ItemOperation::PatchItem {
                    item_key,
                    expected_version,
                    changes,
                })
            }
            ItemOperation::TrashItem {
                ref item_key,
                ..
            } => {
                self.item("trash_item", item_key).await?;
                Ok(op)
            }
            ItemOperation::PatchNote {
                ref note_key,
                ..
            } => {
                self.item("patch_note", note_key).await?;
                Ok(op)
            }
            ItemOperation::UpdateTags {
                ref item_key,
                ..
            } => {
                self.item("update_tags", item_key).await?;
                Ok(op)
            }
            ItemOperation::CreateNote {
                ref parent_item_key,
                ..
            } => {
                self.item("create_note", parent_item_key).await?;
                Ok(op)
            }
            ItemOperation::UpdateRelations {
                ref item_key,
                ref add,
                ..
            } => {
                let name = "update_relations";
                self.item(name, item_key).await?;
                for related in add.iter().flatten().filter_map(|relation| related_item(&relation.target)) {
                    self.item(name, related).await?;
                }
                Ok(op)
            }
            ItemOperation::UpdateCollections {
                item_key,
                expected_version,
                add,
                remove,
                set,
            } => {
                let name = "update_collections";
                let item = self.item(name, &item_key).await?;
                for key in remove.iter().flatten() {
                    collection(name, self.set, key)?;
                }
                // The in-scope collections the agent asks for.
                let wanted: Vec<String> = match set {
                    Some(set) => set,
                    None => {
                        let mut wanted: Vec<String> = item
                            .data
                            .collections
                            .iter()
                            .filter(|key| {
                                self.set.has_collection(key) && !remove.iter().flatten().any(|gone| gone == *key)
                            })
                            .cloned()
                            .collect();
                        wanted.extend(add.into_iter().flatten().filter(|key| !item.data.collections.contains(key)));
                        wanted
                    }
                };
                let child = item.data.parent_item.is_some();
                Ok(ItemOperation::UpdateCollections {
                    set: Some(memberships(name, self.set, &item_key, &item.data.collections, child, &wanted)?),
                    item_key,
                    expected_version,
                    add: None,
                    remove: None,
                })
            }
        }
    }

    pub(super) async fn attachment_operation(&self, op: AttachmentOperation) -> Checked<AttachmentOperation> {
        let (name, key) = match &op {
            AttachmentOperation::AttachFile {
                parent_item_key,
                ..
            } => ("attach_file", parent_item_key),
            AttachmentOperation::ReplaceFile {
                attachment_key,
                ..
            } => ("replace_file", attachment_key),
            AttachmentOperation::TrashAttachment {
                attachment_key,
                ..
            } => ("trash_attachment", attachment_key),
        };
        self.item(name, key).await?;
        Ok(op)
    }
}

/// Checks a collection operation: new collections go into the scope, the scoped ones stay put.
fn collection_operation(set: &ScopeSet, op: CollectionOperation) -> Checked<CollectionOperation> {
    match op {
        CollectionOperation::CreateCollection {
            name,
            parent_collection_key,
        } => {
            let parent = match parent_collection_key {
                Some(parent) => collection("create_collection", set, &parent).map(|()| parent)?,
                None => first("create_collection", set)?,
            };
            Ok(CollectionOperation::CreateCollection {
                name,
                parent_collection_key: Some(parent),
            })
        }
        CollectionOperation::RenameCollection {
            ref collection_key,
            ..
        } => collection("rename_collection", set, collection_key).map(|()| op),
        CollectionOperation::ReparentCollection {
            ref collection_key,
            ref parent_collection_key,
            ..
        } => {
            let name = "reparent_collection";
            movable(set, name, collection_key)?;
            match parent_collection_key {
                Some(parent) => collection(name, set, parent)?,
                None => return Err(refused(name, collection_key, "the top level is outside the scope")),
            }
            Ok(op)
        }
        CollectionOperation::TrashCollection {
            ref collection_key,
            ..
        } => movable(set, "trash_collection", collection_key).map(|()| op),
    }
}

/// A collection in scope that is not one of the scoped collections themselves.
fn movable(set: &ScopeSet, op: &str, key: &str) -> Checked<()> {
    collection(op, set, key)?;
    if set.is_root(key) {
        return Err(refused(op, key, "a collection the server is limited to cannot be moved or trashed"));
    }
    Ok(())
}
