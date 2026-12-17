//! Page counts that weight the index commands' progress and estimates.
//!
//! A target's weight is its PDF page count: read from the local PDF before extraction, from the
//! MinerU result once one exists, and estimated from the file size when neither is available.
//! Synchronous: callers run these on the blocking executor.

use std::path::Path;

use serde::Deserialize;

use crate::semantic::mineru::document::Document;

/// Bytes per page assumed when no page count can be read.
pub(crate) const ESTIMATED_BYTES_PER_PAGE: u64 = 100 * 1024;

/// A target's page count, or an estimate of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageCount {
    pub(crate) pages: u32,
    pub(crate) estimated: bool,
}

impl PageCount {
    pub(crate) const fn exact(pages: u32) -> Self {
        Self {
            pages,
            estimated: false,
        }
    }

    /// One page per [`ESTIMATED_BYTES_PER_PAGE`], at least one; one page when the size is unknown.
    pub(crate) fn estimate(bytes: Option<u64>) -> Self {
        let pages = bytes.map_or(1, |bytes| bytes.div_ceil(ESTIMATED_BYTES_PER_PAGE).max(1));
        Self {
            pages: u32::try_from(pages).unwrap_or(u32::MAX),
            estimated: true,
        }
    }

    /// The local PDF's page count, else the estimate from `bytes`.
    pub(crate) fn of_pdf(path: Option<&Path>, bytes: Option<u64>) -> Self {
        path.and_then(pdf_pages).map_or_else(|| Self::estimate(bytes), Self::exact)
    }
}

/// The page count of a PDF from its cross-reference table, trailer and page tree (not its
/// content). `None` for unreadable or encrypted files and empty page trees.
pub(crate) fn pdf_pages(path: &Path) -> Option<u32> {
    lopdf::Document::load_metadata(path).ok().map(|metadata| metadata.page_count).filter(|pages| *pages > 0)
}

/// The page count of a parsed MinerU result: one more than its last page index.
pub(crate) fn document_pages(document: &Document) -> Option<u32> {
    document.pages.iter().map(|page| page.page_idx).max().map(|last| last.saturating_add(1))
}

/// The page count of a `structured_content.json`, reading only the page indexes.
pub(crate) fn result_pages(structured: &[u8]) -> Option<u32> {
    #[derive(Deserialize)]
    struct Pages {
        #[serde(default)]
        pages: Vec<PageIndex>,
    }
    #[derive(Deserialize)]
    struct PageIndex {
        page_idx: u32,
    }
    let pages: Pages = serde_json::from_slice(structured).ok()?;
    pages.pages.iter().map(|page| page.page_idx).max().map(|last| last.saturating_add(1))
}

/// Writes a PDF of `pages` empty pages, for tests.
#[cfg(test)]
pub(crate) fn write_test_pdf(path: &Path, pages: usize) {
    use lopdf::{Document as Pdf, Object, dictionary};

    let mut pdf = Pdf::with_version("1.5");
    let tree = pdf.new_object_id();
    let kids: Vec<Object> = (0..pages)
        .map(|_| {
            pdf.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => tree,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            })
            .into()
        })
        .collect();
    let count = i64::try_from(pages).expect("page count");
    pdf.objects.insert(tree, Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => count}));
    let catalog = pdf.add_object(dictionary! {"Type" => "Catalog", "Pages" => tree});
    pdf.trailer.set("Root", catalog);
    pdf.save(path).expect("writes the test PDF");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::document;

    #[test]
    fn local_pdfs_are_counted_from_their_page_tree() {
        let dir = tempfile::tempdir().expect("dir");
        for pages in [1, 3, 12] {
            let path = dir.path().join(format!("{pages}.pdf"));
            write_test_pdf(&path, pages);
            assert_eq!(pdf_pages(&path), Some(pages as u32));
            assert_eq!(PageCount::of_pdf(Some(&path), Some(1)), PageCount::exact(pages as u32));
        }
    }

    #[test]
    fn unreadable_or_missing_pdfs_fall_back_to_the_size_estimate() {
        let dir = tempfile::tempdir().expect("dir");
        let broken = dir.path().join("broken.pdf");
        std::fs::write(&broken, b"%PDF-1.5\nnot really a PDF").expect("write");
        assert_eq!(pdf_pages(&broken), None);
        assert_eq!(pdf_pages(&dir.path().join("missing.pdf")), None);
        let estimate = PageCount::of_pdf(Some(&broken), Some(2 * ESTIMATED_BYTES_PER_PAGE + 1));
        assert_eq!(
            estimate,
            PageCount {
                pages: 3,
                estimated: true
            }
        );
        assert_eq!(PageCount::of_pdf(None, None).pages, 1, "web-only attachment of unknown size");
        assert_eq!(PageCount::estimate(Some(10)).pages, 1, "never zero");
    }

    #[test]
    fn results_are_counted_by_their_last_page_index() {
        let fixture = include_bytes!("mineru/fixtures/structured_content.json");
        let parsed = document::parse(fixture).expect("fixture parses");
        let expected = document_pages(&parsed).expect("pages");
        assert_eq!(result_pages(fixture), Some(expected));
        let sparse = br#"{"pages":[{"page_idx":0,"blocks":[]},{"page_idx":9}]}"#;
        assert_eq!(result_pages(sparse), Some(10), "blank pages MinerU left out still count");
        assert_eq!(result_pages(br#"{"pages":[]}"#), None);
        assert_eq!(result_pages(b"not json"), None);
    }
}
