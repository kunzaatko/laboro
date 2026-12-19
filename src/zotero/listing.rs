//! `laboro item list`: the Zotero `data` of the selected top-level items, read-only.
//!
//! Selection reuses the parent resolution of the index commands and `item enrich`: `--item` keys,
//! citation keys or exact titles (an attachment key selects its parent), `--collection` keys or
//! names with their subcollections, or the whole library. Each item is listed once, in selection
//! order.

use serde_json::Value;

use crate::text::safe_text;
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

/// The cells of an item's row: key, citation key, item type, year and title, with control
/// characters (tabs and newlines among them) turned into spaces.
fn cells(data: &Value) -> [String; 5] {
    let text = |field: &str| safe_text(data.get(field).and_then(Value::as_str).unwrap_or_default()).trim().to_owned();
    let date = text("date");
    [text("key"), text("citationKey"), text("itemType"), year(&date).to_owned(), text("title")]
}

const KEY: usize = 0;
const CITATION_KEY: usize = 1;
const ITEM_TYPE: usize = 2;
const TITLE: usize = 4;
const HEADERS: [&str; 5] = ["Key", "Citation key", "Type", "Year", "Title"];
/// Spaces between two columns.
const GAP: usize = 2;
/// Narrowest title column kept before dropping the citation key, then the item type column.
const MIN_TITLE: usize = 20;

/// One tab-separated line for piped output: key, item type, year, citation key, title, whole.
pub(crate) fn line(data: &Value) -> String {
    let [key, citation_key, item_type, year, title] = cells(data);
    format!("{key}\t{item_type}\t{year}\t{citation_key}\t{title}")
}

/// The terminal listing fitted to `width` columns: bold headers, then one line per item of
/// aligned key (dim), citation key, item type and year columns as wide as their widest value,
/// and the title (italic) truncated with `…` to the rest of the width. When the title would get
/// fewer than [`MIN_TITLE`] columns, the citation key and then the item type column are dropped.
/// Styles apply only where stdout shows colours. No items, no lines.
pub(crate) fn table(items: &[Value], width: usize) -> Vec<String> {
    if items.is_empty() {
        return Vec::new();
    }
    let rows: Vec<[String; 5]> = items.iter().map(cells).collect();
    let widest = |column: usize| {
        rows.iter().map(|row| console::measure_text_width(&row[column])).fold(HEADERS[column].len(), usize::max)
    };
    let mut columns: Vec<(usize, usize)> = (KEY..TITLE).map(|column| (column, widest(column))).collect();
    let fixed = |columns: &[(usize, usize)]| columns.iter().map(|(_, width)| width + GAP).sum::<usize>();
    for dropped in [CITATION_KEY, ITEM_TYPE] {
        if width.saturating_sub(fixed(&columns)) >= MIN_TITLE {
            break;
        }
        columns.retain(|(column, _)| *column != dropped);
    }
    let title_width = width.saturating_sub(fixed(&columns)).max(1);
    let render = |cells: [&str; 5], style: &dyn Fn(usize, &str) -> String| {
        let mut line = String::new();
        for &(column, width) in &columns {
            let cell = cells[column];
            line.push_str(&style(column, cell));
            line.push_str(&" ".repeat(width.saturating_sub(console::measure_text_width(cell)) + GAP));
        }
        line + &style(TITLE, &console::truncate_str(cells[TITLE], title_width, "…"))
    };
    let mut lines = vec![render(HEADERS, &|_, cell| console::style(cell).bold().to_string())];
    lines.extend(rows.iter().map(|row| {
        render(row.each_ref().map(String::as_str), &|column, cell| match column {
            KEY => console::style(cell).dim().to_string(),
            TITLE => console::style(cell).italic().to_string(),
            _ => cell.to_owned(),
        })
    }));
    lines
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
            "citationKey": "smith2023optics", "title": "A\ttitle\nwith breaks"});
        assert_eq!(line(&data), "ABCD1234\tjournalArticle\t2023\tsmith2023optics\tA title with breaks");
        assert_eq!(line(&json!({"key": "NOTE0001", "itemType": "note"})), "NOTE0001\tnote\t\t\t");
        let long = "Long ".repeat(60);
        assert!(line(&json!({"key": "LONG0001", "itemType": "book", "title": long})).ends_with(long.trim()));
    }

    fn items() -> Vec<Value> {
        vec![
            json!({"key": "ABCD1234", "itemType": "journalArticle", "date": "2023-03-12",
                "citationKey": "smith2023optics", "title": "Adaptive optics ".repeat(13)}),
            json!({"key": "EFGH5678", "itemType": "book", "date": "1993", "title": "Short"}),
            json!({"key": "IJKL9012", "itemType": "conferencePaper", "citationKey": "lee2001",
                "title": "Řídké\tmatice a 東京 ".repeat(10)}),
        ]
    }

    /// The column each header starts at, in characters.
    fn header_starts(header: &str) -> Vec<(usize, &'static str)> {
        HEADERS
            .iter()
            .filter_map(|name| header.find(name).map(|byte| (header[..byte].chars().count(), *name)))
            .collect()
    }

    #[test]
    fn tables_fit_the_width_and_align_columns() {
        let items = items();
        for (width, kept) in [
            (120, &["Key", "Citation key", "Type", "Year", "Title"][..]),
            (80, &["Key", "Citation key", "Type", "Year", "Title"][..]),
            (60, &["Key", "Type", "Year", "Title"][..]),
            (40, &["Key", "Year", "Title"][..]),
        ] {
            let lines = table(&items, width);
            assert_eq!(lines.len(), items.len() + 1);
            for line in &lines {
                assert!(console::measure_text_width(line) <= width, "{line:?} is wider than {width}");
            }
            let starts = header_starts(&lines[0]);
            assert_eq!(starts.iter().map(|(_, name)| *name).collect::<Vec<_>>(), kept, "at {width}");
            let title_start = starts.last().map(|(start, _)| *start).expect("title column");
            for (line, item) in lines[1..].iter().zip(&items) {
                let title: String = line.chars().skip(title_start).collect();
                let whole = safe_text(item["title"].as_str().unwrap_or_default()).trim().to_owned();
                if console::measure_text_width(&whole) > width - title_start {
                    assert!(title.ends_with('…'), "{title:?} at {width}");
                    assert!(whole.starts_with(title.trim_end_matches('…')), "{title:?} at {width}");
                } else {
                    assert_eq!(title, whole);
                }
                // Every kept column starts where its header does.
                let row = cells(item);
                for (start, name) in &starts[..starts.len() - 1] {
                    let column = HEADERS.iter().position(|header| header == name).expect("a header");
                    let cell: String = line.chars().skip(*start).take(row[column].chars().count()).collect();
                    assert_eq!(cell, row[column], "{name} at {width}: {line:?}");
                    assert!(*start == 0 || line.chars().nth(start - 1) == Some(' '), "{name} at {width}: {line:?}");
                }
            }
        }
        assert!(table(&[], 80).is_empty());
    }
}
