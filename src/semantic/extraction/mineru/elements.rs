//! Handwritten MinerU text behavior for generated typed content structs.
//!
//! Structural access (`kind`, bbox and nested source discriminators) is included
//! from the schema-driven output in [`super::generated`]. This module keeps only
//! the provider-specific deterministic text projection.

use super::generated::{
    AlgorithmContent, ChartContent, CodeContent, EquationInterlineContent, ImageContent, ListContent,
    PageAsideTextContent, PageFooterContent, PageFootnoteContent, PageHeaderContent, PageNumberContent,
    ParagraphContent, TableContent, TitleContent,
};

/// Common behavior seam for typed MinerU content payloads.
pub(crate) trait MineruElement {
    /// Deterministically derive this element's plain-text chunk content.
    fn text(&self) -> String;
}

impl MineruElement for ParagraphContent {
    fn text(&self) -> String {
        self.paragraph_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for TitleContent {
    fn text(&self) -> String {
        self.title_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for CodeContent {
    fn text(&self) -> String {
        self.code_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for AlgorithmContent {
    fn text(&self) -> String {
        self.algorithm_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageAsideTextContent {
    fn text(&self) -> String {
        self.page_aside_text_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageFooterContent {
    fn text(&self) -> String {
        self.page_footer_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageFootnoteContent {
    fn text(&self) -> String {
        self.page_footnote_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageHeaderContent {
    fn text(&self) -> String {
        self.page_header_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for PageNumberContent {
    fn text(&self) -> String {
        self.page_number_content.iter().map(|it| it.content.clone()).collect::<Vec<_>>().join(" ")
    }
}

impl MineruElement for ListContent {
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
    fn text(&self) -> String {
        self.content.clone()
    }
}

impl MineruElement for ImageContent {
    fn text(&self) -> String {
        self.content.clone()
    }
}

impl MineruElement for EquationInterlineContent {
    fn text(&self) -> String {
        self.math_content.clone()
    }
}

impl MineruElement for TableContent {
    fn text(&self) -> String {
        self.html.clone()
    }
}
