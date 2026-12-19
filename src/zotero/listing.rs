//! `laboro item list`: the Zotero `data` of the selected top-level items, read-only.
//!
//! Selection reuses the parent resolution of the index commands and `item enrich`: `--item` keys,
//! citation keys or exact titles (an attachment key selects its parent), `--collection` keys or
//! names with their subcollections, or the whole library. Each item is listed once, in selection
//! order.

use serde_json::Value;

use crate::zotero::driver::ZoteroDriver;
use crate::zotero::indexing::IndexingSource as _;
use crate::zotero::indexing_service::IndexingSourceError;
use crate::zotero::indexing_source::{ItemSelector, ResolvedParentItem};

/// Why a listing failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ListError {
    #[error("no item matches `{0}`")]
    NoMatch(String),
    #[error("item selector must not be empty")]
    EmptySelector,
    #[error(transparent)]
    Source(#[from] IndexingSourceError),
}

/// What to list. Without items and collections, `all` is implied.
pub(crate) struct ListRequest<'a> {
    pub(crate) items: &'a [String],
    pub(crate) collections: &'a [String],
    pub(crate) all: bool,
}

/// The `data` objects of the selected items, each once, in selection order. `step` names what is
/// being read, for a progress display.
pub(crate) async fn list(
    zotero: &ZoteroDriver,
    request: &ListRequest<'_>,
    step: impl Fn(&str),
) -> Result<Vec<Value>, ListError> {
    let mut parents: Vec<ResolvedParentItem> = Vec::new();
    let parsed: Vec<(&String, ItemSelector)> =
        request.items.iter().map(|item| (item, ItemSelector::parse(item))).collect();
    if parsed.iter().any(|(_, selector)| selector.is_empty()) {
        return Err(ListError::EmptySelector);
    }
    // Keys are read in batches; citation keys and titles are searched one by one.
    let keys: Vec<String> = parsed
        .iter()
        .filter_map(|(_, selector)| match selector {
            ItemSelector::Key(key) => Some(key.clone()),
            ItemSelector::CitationKeyOrTitle(_) => None,
        })
        .collect();
    let mut by_key = std::collections::HashMap::new();
    if !keys.is_empty() {
        step(&format!("reading {} items", keys.len()));
        by_key.extend(zotero.resolve_parent_keys(&keys).await?);
    }
    let searches =
        parsed.iter().filter(|(_, selector)| matches!(selector, ItemSelector::CitationKeyOrTitle(_))).count();
    let mut searched = 0;
    for (item, selector) in &parsed {
        let resolved = match selector {
            ItemSelector::Key(key) => match by_key.remove(key) {
                Some(result) => result,
                // A repeated key: its first occurrence already resolved it.
                None => continue,
            },
            ItemSelector::CitationKeyOrTitle(_) => {
                searched += 1;
                step(&format!("searching citation keys and titles {searched}/{searches}"));
                zotero.resolve_parent(selector).await
            }
        };
        match resolved {
            Ok(parent) => parents.push(parent),
            Err(IndexingSourceError::ParentNotFound) => return Err(ListError::NoMatch((*item).clone())),
            Err(error) if is_not_found(&error) => return Err(ListError::NoMatch((*item).clone())),
            Err(error) => return Err(error.into()),
        }
    }
    if request.all || (request.items.is_empty() && request.collections.is_empty()) {
        step("listing the Zotero library");
        parents.extend(zotero.all_parents().await?);
    } else {
        for collection in request.collections {
            step(&format!("listing collection {collection}"));
            parents.extend(zotero.collection_parents(collection).await?);
        }
    }
    Ok(dedup(parents))
}

/// Whether a key read found no item (the 404 a single read gives).
fn is_not_found(error: &IndexingSourceError) -> bool {
    matches!(
        error,
        IndexingSourceError::Read(crate::zotero::contracts::ReadError(crate::zotero::transport::ZoteroApiError::Api {
            status: 404,
            ..
        }))
    )
}

/// Keeps the first item of each key, in order.
fn dedup(parents: Vec<ResolvedParentItem>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    parents.into_iter().filter(|parent| seen.insert(parent.key.clone())).map(|parent| parent.data).collect()
}

/// One tab-separated line: key, item type, year, title (tabs and newlines in the title become
/// spaces).
pub(crate) fn line(data: &Value) -> String {
    let text = |field: &str| data.get(field).and_then(Value::as_str).unwrap_or_default();
    let title = text("title").replace(['\t', '\n', '\r'], " ");
    format!("{}\t{}\t{}\t{}", text("key"), text("itemType"), year(text("date")), title.trim())
}

/// The first four-digit run of a Zotero date (`2023-3-12`, `5/1993`, `Spring 2001`), or empty.
fn year(date: &str) -> &str {
    let bytes = date.as_bytes();
    (0..bytes.len().saturating_sub(3))
        .find(|&start| {
            bytes[start..start + 4].iter().all(u8::is_ascii_digit)
                && !bytes.get(start + 4).is_some_and(u8::is_ascii_digit)
                && (start == 0 || !bytes[start - 1].is_ascii_digit())
        })
        .map_or("", |start| &date[start..start + 4])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn years_come_from_zotero_dates() {
        assert_eq!(year("2023-3-12"), "2023");
        assert_eq!(year("5/1993"), "1993");
        assert_eq!(year("Spring 2001"), "2001");
        assert_eq!(year("12345"), "");
        assert_eq!(year(""), "");
    }

    #[test]
    fn lines_are_tab_separated() {
        let data = json!({"key": "ABCD1234", "itemType": "journalArticle", "date": "2023-03-12",
            "title": "A\ttitle\nwith breaks"});
        assert_eq!(line(&data), "ABCD1234\tjournalArticle\t2023\tA title with breaks");
        assert_eq!(line(&json!({"key": "NOTE0001", "itemType": "note"})), "NOTE0001\tnote\t\t");
    }
}
