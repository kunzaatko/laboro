//! Zotero desktop links stored in the `links` payload root: `zotero://select` for the parent item
//! and `zotero://open-pdf` for the attachment and each of a chunk's pages.
//!
//! Zotero's protocol handler reads `?page=N` as the physical, 1-based page (`pageIndex = N - 1`),
//! which is how MinerU numbers pages, not as the printed page label.

use serde_json::{Value, json};

use crate::zotero::indexing_source::{LibraryIdentity, LibraryType};

/// The links shared by every point of one attachment; page links are derived per point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachmentLinks {
    /// `zotero://select/{library}/items/{parent_key}`
    pub(crate) item: String,
    /// `zotero://open-pdf/{library}/items/{attachment_key}`
    pub(crate) pdf: String,
}

impl AttachmentLinks {
    /// The library part is `library` for a user library (whatever its ID) and `groups/{id}` for a
    /// group library. A standalone attachment is its own parent.
    pub(crate) fn new(library: LibraryIdentity, parent_key: &str, attachment_key: &str) -> Self {
        let part = library_part(library);
        Self {
            item: format!("zotero://select/{part}/items/{parent_key}"),
            pdf: format!("zotero://open-pdf/{part}/items/{attachment_key}"),
        }
    }

    /// `{item, pdf}`: the part the parent hash covers, so a changed library identity rewrites it.
    pub(crate) fn shared(&self) -> Value {
        json!({"item": self.item, "pdf": self.pdf})
    }

    /// The `links` root of a point spanning `pages`: one page link per page, in order.
    pub(crate) fn root(&self, pages: &[u32]) -> Value {
        let pages: Vec<String> = pages.iter().map(|page| format!("{}?page={page}", self.pdf)).collect();
        json!({"item": self.item, "pdf": self.pdf, "pages": pages})
    }
}

/// `library` for a user library (whatever its ID), `groups/{id}` for a group library.
fn library_part(library: LibraryIdentity) -> String {
    match library.library_type {
        LibraryType::Users => "library".to_owned(),
        LibraryType::Groups => format!("groups/{}", library.library_id),
    }
}

/// The `links` root of an item's document point: `{item}` selects the item.
pub(crate) fn item_links(library: LibraryIdentity, item_key: &str) -> Value {
    json!({"item": item_link(library, item_key)})
}

/// `zotero://select/{library}/items/{item_key}`: selects the item in Zotero desktop.
pub(crate) fn item_link(library: LibraryIdentity, item_key: &str) -> String {
    format!("zotero://select/{}/items/{item_key}", library_part(library))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_library_links_use_the_library_part() {
        let links = AttachmentLinks::new(LibraryIdentity::new(LibraryType::Users, 12_132_660), "PAR12345", "ATT12345");
        assert_eq!(
            links.root(&[3, 4]),
            json!({
                "item": "zotero://select/library/items/PAR12345",
                "pdf": "zotero://open-pdf/library/items/ATT12345",
                "pages": [
                    "zotero://open-pdf/library/items/ATT12345?page=3",
                    "zotero://open-pdf/library/items/ATT12345?page=4",
                ],
            })
        );
        assert_eq!(links.shared(), json!({"item": links.item, "pdf": links.pdf}), "the shared part has no pages");
    }

    #[test]
    fn group_library_links_name_the_group() {
        let links = AttachmentLinks::new(LibraryIdentity::new(LibraryType::Groups, 4711), "PAR12345", "ATT12345");
        assert_eq!(links.item, "zotero://select/groups/4711/items/PAR12345");
        assert_eq!(links.pdf, "zotero://open-pdf/groups/4711/items/ATT12345");
        assert_eq!(links.root(&[]), json!({"item": links.item, "pdf": links.pdf, "pages": []}));
        assert_eq!(
            item_links(LibraryIdentity::new(LibraryType::Groups, 4711), "PAR12345"),
            json!({"item": "zotero://select/groups/4711/items/PAR12345"})
        );
    }
}
