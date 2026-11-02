//! The MinerU element seam.
//!
//! Every parsed `content_list_v2` element is a pair of a bounding box (on the
//! Typify-generated container enum) and a *typed content* struct (the per-type
//! payload, e.g. [`ParagraphContent`], [`TableContent`]). The per-type content
//! structs are the element types; this module gives them a common
//! [`MineruElement`] seam (`kind` + `text`) so consumers depend on behavior
//! rather than matching variants themselves.
//!
//! Bounding boxes are intentionally NOT part of the seam: they live on the
//! container enum's variants (not on the content structs), so exposing them
//! through [`MineruElement`] would leak container layout into the content
//! contract. [`ContentListV2SchemaElement::parts`] splits an element into its
//! bbox and its content-view so the chunker can attach the bbox to a chunk
//! while the content provides kind/text through the trait.
//!
//! The generated enum is an internally-tagged (`tag = "type"`) union, so the
//! discriminator value is not stored as a field — `kind()` on each content
//! type recovers it (the tag maps 1:1 to a content type). The trait hides that
//! representation detail from callers.

use super::generated::{
    AlgorithmContent, ChartContent, CodeContent, ContentListV2SchemaElement, EquationInterlineContent, ImageContent,
    ListContent, PageAsideTextContent, PageFooterContent, PageFootnoteContent, PageHeaderContent, PageNumberContent,
    ParagraphContent, TableContent, TitleContent,
};
use crate::semantic::chunking::BBox;

/// Common seam implemented by every MinerU element content type.
///
/// Abstracts the element's semantic kind and its deterministic plain-text
/// content so provider consumers (chunker, renderer, tests) never match
/// generated variants directly.
pub(crate) trait MineruElement {
    /// The element's discriminator tag (its top-level `type` value).
    fn kind(&self) -> &'static str;

    /// Deterministically derive this element's plain-text content as chunk text.
    fn text(&self) -> String;

    /// The rendering form of [`MineruElement::text`] (a stable payload fact:
    /// `"text"` for plain text, `"html"` for HTML fragments, `"image"` for
    /// image captions/charts, `"math"` for LaTeX fragments).
    fn content_type(&self) -> &'static str;
}

impl MineruElement for ParagraphContent {
    fn kind(&self) -> &'static str {
        "paragraph"
    }

    fn text(&self) -> String {
        self.paragraph_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }

    fn content_type(&self) -> &'static str {
        "text"
    }
}

impl MineruElement for TitleContent {
    fn kind(&self) -> &'static str {
        "title"
    }

    fn text(&self) -> String {
        self.title_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }

    fn content_type(&self) -> &'static str {
        "text"
    }
}

impl MineruElement for CodeContent {
    fn kind(&self) -> &'static str {
        "code"
    }

    fn text(&self) -> String {
        self.code_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for AlgorithmContent {
    fn kind(&self) -> &'static str {
        "algorithm"
    }

    fn text(&self) -> String {
        self.algorithm_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageAsideTextContent {
    fn kind(&self) -> &'static str {
        "page_aside_text"
    }

    fn text(&self) -> String {
        self.page_aside_text_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageFooterContent {
    fn kind(&self) -> &'static str {
        "page_footer"
    }

    fn text(&self) -> String {
        self.page_footer_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageFootnoteContent {
    fn kind(&self) -> &'static str {
        "page_footnote"
    }

    fn text(&self) -> String {
        self.page_footnote_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageHeaderContent {
    fn kind(&self) -> &'static str {
        "page_header"
    }

    fn text(&self) -> String {
        self.page_header_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageNumberContent {
    fn kind(&self) -> &'static str {
        "page_number"
    }

    fn text(&self) -> String {
        self.page_number_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for ListContent {
    fn kind(&self) -> &'static str {
        "list"
    }

    fn text(&self) -> String {
        self.list_items
            .iter()
            .flat_map(|item| item.item_content.iter())
            .map(|it| it.content.clone())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl MineruElement for ChartContent {
    fn kind(&self) -> &'static str {
        "chart"
    }

    fn text(&self) -> String {
        self.content.clone()
    }
}

impl MineruElement for ImageContent {
    fn kind(&self) -> &'static str {
        "image"
    }

    fn text(&self) -> String {
        self.content.clone()
    }
}

impl MineruElement for EquationInterlineContent {
    fn kind(&self) -> &'static str {
        "equation_interline"
    }

    fn text(&self) -> String {
        self.math_content.clone()
    }
}

impl MineruElement for TableContent {
    fn kind(&self) -> &'static str {
        "table"
    }

    fn text(&self) -> String {
        self.html.clone()
    }
}

impl ContentListV2SchemaElement {
    /// Split an element into its bounding box and its typed content (seen via
    /// the common [`MineruElement`] seam).
    ///
    /// The bounding box is returned separately because it lives on the container
    /// variant, not on the content structs; the chunker attaches it to a chunk
    /// location while `kind`/`text` come from the returned content view.
    pub(crate) fn parts(&self) -> ([i32; 4], &dyn MineruElement) {
        match self {
            Self::Algorithm {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Chart {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Code {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::EquationInterline {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Image {
                bbox,
                content,
                ..
            } => (bbox_to_i32(bbox), content),
            Self::List {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::PageAsideText {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::PageFooter {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::PageFootnote {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::PageHeader {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::PageNumber {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Paragraph {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Table {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
            Self::Title {
                bbox,
                content,
            } => (bbox_to_i32(bbox), content),
        }
    }
}

/// Convert a bbox coordinate vector to `[x0, y0, x1, y1]`.
///
/// The bbox is a hard 4-element invariant: MinerU guarantees exactly four
/// coordinates (`x0, y0, x1, y1`), so anything else is a schema/contract
/// violation. `expect` (rather than `?`) makes a malformed MinerU bbox a hard
/// failure instead of silently dropping the bounding box.
fn bbox_to_i32(coords: &[i64]) -> [i32; 4] {
    let len = coords.len();
    assert_eq!(len, 4, "MinerU output bbox has 4 elements, got {len}");
    let mut out = [0i32; 4];
    for (i, c) in coords.iter().enumerate() {
        out[i] = i32::try_from(*c).expect("MinerU output bbox has i32-coordinate values");
    }
    out
}
