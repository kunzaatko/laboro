//! Handwritten structural accessors for the generated `content_list_v2`
//! element union.

use super::generated::ContentListV2SchemaElement as Element;

impl Element {
    /// The element's `type` discriminator.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Algorithm {
                ..
            } => "algorithm",
            Self::Chart {
                ..
            } => "chart",
            Self::Code {
                ..
            } => "code",
            Self::EquationInterline {
                ..
            } => "equation_interline",
            Self::Image {
                ..
            } => "image",
            Self::List {
                ..
            } => "list",
            Self::PageAsideText {
                ..
            } => "page_aside_text",
            Self::PageFooter {
                ..
            } => "page_footer",
            Self::PageFootnote {
                ..
            } => "page_footnote",
            Self::PageHeader {
                ..
            } => "page_header",
            Self::PageNumber {
                ..
            } => "page_number",
            Self::Paragraph {
                ..
            } => "paragraph",
            Self::Table {
                ..
            } => "table",
            Self::Title {
                ..
            } => "title",
        }
    }

    /// The raw bounding-box coordinates, when present.
    pub(crate) fn bbox_coords(&self) -> Option<&[i64]> {
        match self {
            Self::Algorithm {
                bbox,
                ..
            }
            | Self::Chart {
                bbox,
                ..
            }
            | Self::Code {
                bbox,
                ..
            }
            | Self::EquationInterline {
                bbox,
                ..
            }
            | Self::Image {
                bbox,
                ..
            }
            | Self::List {
                bbox,
                ..
            }
            | Self::PageAsideText {
                bbox,
                ..
            }
            | Self::PageFooter {
                bbox,
                ..
            }
            | Self::PageFootnote {
                bbox,
                ..
            }
            | Self::PageHeader {
                bbox,
                ..
            }
            | Self::PageNumber {
                bbox,
                ..
            }
            | Self::Paragraph {
                bbox,
                ..
            }
            | Self::Table {
                bbox,
                ..
            }
            | Self::Title {
                bbox,
                ..
            } => bbox.as_deref(),
        }
    }

    /// Sorted, deduplicated string `type` discriminators found anywhere in the
    /// element's `content`.
    #[cfg(test)]
    pub(crate) fn nested_types(&self) -> Vec<String> {
        fn collect(value: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, child) in map {
                        if let ("type", Some(name)) = (key.as_str(), child.as_str()) {
                            found.insert(name.to_owned());
                        }
                        collect(child, found);
                    }
                }
                serde_json::Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
                _ => {}
            }
        }
        let mut found = std::collections::BTreeSet::new();
        if let Some(content) = serde_json::to_value(self).ok().and_then(|value| value.get("content").cloned()) {
            collect(&content, &mut found);
        }
        found.into_iter().collect()
    }
}
