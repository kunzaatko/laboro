//! MinerU extraction provider.
//!
//! MinerU is an external document-extraction service behind a Rust integration
//! layer: a one-shot local `uvx` CLI invocation ([`cli`]). The provider owns the
//! artifact bundle it returns and the validation rules for that bundle.
//!
//! - [`generated`] — Typify-generated `content_list_v2` types and structural
//!   accessors from the version-controlled JSON Schemas.
//! - [`MineruArtifactBundle`] — the named artifacts of one extraction.
//! - [`validate_bundle_artifacts`] — the single rule for a reusable bundle.

use std::collections::BTreeMap;

mod cli;
mod elements;
mod generated;

pub(crate) use cli::{MineruCliBackend, MineruCliConfig, MineruCliError, PINNED_MINERU_VERSION};

use crate::semantic::extraction::ArtifactName;

use generated::ContentListV2SchemaElement as Element;

/// The artifacts a valid MinerU bundle must hold exactly one of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequiredArtifact {
    /// The Markdown rendering (basename ending exactly `.md`).
    Markdown,
    /// The structured output (basename ending exactly `_content_list_v2.json`).
    ContentListV2,
}

impl RequiredArtifact {
    fn suffix(self) -> &'static str {
        match self {
            Self::Markdown => ".md",
            Self::ContentListV2 => "_content_list_v2.json",
        }
    }
}

impl std::fmt::Display for RequiredArtifact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Markdown => "Markdown",
            Self::ContentListV2 => "`content_list_v2`",
        })
    }
}

/// Selects the single name of the required `kind` among `names`: `Missing` when
/// there is none, `Ambiguous` (listing the candidates) when there are several.
fn the_one<'a>(
    names: impl Iterator<Item = &'a ArtifactName>,
    kind: RequiredArtifact,
) -> Result<&'a ArtifactName, MineruParseError> {
    let mut matching = names.filter(|name| name.as_str().ends_with(kind.suffix()));
    match (matching.next(), matching.next()) {
        (None, _) => Err(MineruParseError::Missing(kind)),
        (Some(one), None) => Ok(one),
        (Some(first), Some(second)) => {
            let all = [first, second].into_iter().chain(matching).map(ArtifactName::as_str).collect::<Vec<_>>();
            Err(MineruParseError::Ambiguous(kind, all.join(", ")))
        }
    }
}

/// A failure while deriving a [`MineruDocument`] from a retained bundle's
/// `content_list_v2` artifact (task 5.6).
#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruParseError {
    /// The bundle held no artifact of the required kind.
    #[error("bundle has no {0} artifact")]
    Missing(RequiredArtifact),
    /// The bundle held more than one artifact of the required kind.
    #[error("bundle has ambiguous {0} artifacts: {1}")]
    Ambiguous(RequiredArtifact, String),
    /// The `content_list_v2` artifact could not be parsed into supported elements.
    #[error("failed to parse `content_list_v2` artifact: {0}")]
    ContentListV2(String),
    /// An element carried a malformed bounding box (not exactly four
    /// coordinates).
    #[error("malformed element bounding box: {0}")]
    InvalidBBox(String),
    /// The Markdown artifact was not valid UTF-8.
    #[error("bundle Markdown artifact is not valid UTF-8: {0}")]
    InvalidMarkdownUtf8(String),
}

/// Validates a raw named-artifact map as a canonical MinerU bundle
/// (`ocr-cache-key-invalidation`: "Provider parsing SHALL validate reusable
/// artifact bundles").
///
/// A bundle is valid only when it contains exactly one Markdown artifact
/// (basename ending exactly `.md`) and exactly one `content_list_v2` artifact
/// (basename ending exactly `_content_list_v2.json`), the Markdown decodes as
/// UTF-8, and the structured artifact parses into the generated
/// discriminated element shape and every present bbox has exactly four
/// coordinates. Extraction collection, cache publication, and cache reuse all
/// call this so every path applies the same rule.
pub(crate) fn validate_bundle_artifacts(artifacts: &BTreeMap<ArtifactName, Vec<u8>>) -> Result<(), MineruParseError> {
    let required = |kind| the_one(artifacts.keys(), kind).map(|name| artifacts[name].as_slice());
    std::str::from_utf8(required(RequiredArtifact::Markdown)?)
        .map_err(|e| MineruParseError::InvalidMarkdownUtf8(e.to_string()))?;
    let pages: Vec<Vec<Element>> = serde_json::from_slice(required(RequiredArtifact::ContentListV2)?)
        .map_err(|e| MineruParseError::ContentListV2(e.to_string()))?;
    for (page, elements) in pages.iter().enumerate() {
        for element in elements {
            validate_element_bbox(page, element)?;
        }
    }
    Ok(())
}

/// Validate only present boxes. Absent/null boxes preserve all other element
/// facts; malformed present arrays are invalid artifacts.
fn validate_element_bbox(page: usize, element: &Element) -> Result<(), MineruParseError> {
    if let Some(coords) = element.bbox_coords()
        && coords.len() != 4
    {
        return Err(MineruParseError::InvalidBBox(format!(
            "{} element on page {page} has {} coordinates",
            element.kind(),
            coords.len()
        )));
    }
    Ok(())
}

/// MinerU artifact bundle: the named byte artifacts of one extraction.
#[derive(Debug, Clone)]
pub(crate) struct MineruArtifactBundle {
    artifacts: BTreeMap<ArtifactName, Vec<u8>>,
}

impl MineruArtifactBundle {
    pub(crate) fn new(artifacts: BTreeMap<ArtifactName, Vec<u8>>) -> Self {
        Self {
            artifacts,
        }
    }

    /// The named artifacts in canonical order.
    pub(crate) fn artifacts(&self) -> &BTreeMap<ArtifactName, Vec<u8>> {
        &self.artifacts
    }
}

/// Stable parser schema identity participating in the extraction cache key.
pub(crate) const MINERU_PARSER_SCHEMA_ID: &str = "content_list_v2/2";

#[cfg(test)]
mod schema_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::artifact_map;

    #[test]
    fn optional_bbox_is_accepted_and_malformed_bbox_is_rejected() {
        let paragraph = |bbox: Option<serde_json::Value>| {
            let mut element = serde_json::json!({
                "type": "paragraph",
                "content": { "paragraph_content": [{ "type": "text", "content": "located text" }] }
            });
            if let Some(bbox) = bbox {
                element["bbox"] = bbox;
            }
            element
        };
        let artifacts = |element: serde_json::Value| {
            artifact_map(&[
                ("document.md", b"# document"),
                (
                    "document_content_list_v2.json",
                    &serde_json::to_vec(&serde_json::json!([[element]])).expect("encode fixture"),
                ),
            ])
        };

        for bbox in [None, Some(serde_json::Value::Null), Some(serde_json::json!([0, 0, 0, 0]))] {
            assert!(validate_bundle_artifacts(&artifacts(paragraph(bbox))).is_ok());
        }
        for invalid_bbox in [serde_json::json!([]), serde_json::json!([0, 0, 1]), serde_json::json!([0, 0, 1, 2, 3])] {
            let bundle = artifacts(paragraph(Some(invalid_bbox)));
            assert!(matches!(validate_bundle_artifacts(&bundle), Err(MineruParseError::InvalidBBox(_))));
        }
        for invalid_coordinate in [serde_json::json!([0, 0, "1", 2]), serde_json::json!([0, 0, 1.5, 2])] {
            let raw = paragraph(Some(invalid_coordinate));
            assert!(serde_json::from_value::<Element>(raw.clone()).is_err());
            assert!(matches!(validate_bundle_artifacts(&artifacts(raw)), Err(MineruParseError::ContentListV2(_))));
        }
    }

    #[test]
    fn bundles_need_exactly_one_markdown_and_one_content_list() {
        let missing = artifact_map(&[("d.md", b"# hi")]);
        assert!(matches!(
            validate_bundle_artifacts(&missing),
            Err(MineruParseError::Missing(RequiredArtifact::ContentListV2))
        ));
        let ambiguous = artifact_map(&[("a.md", b"x"), ("b.md", b"y"), ("d_content_list_v2.json", b"[[]]")]);
        assert!(matches!(
            validate_bundle_artifacts(&ambiguous),
            Err(MineruParseError::Ambiguous(RequiredArtifact::Markdown, _))
        ));
    }

    #[test]
    fn nested_types_collect_sorted_deduplicated_discriminators() {
        let paragraph: Element = serde_json::from_value(serde_json::json!({
            "type": "paragraph",
            "bbox": null,
            "content": {"paragraph_content": [
                {"type":"text","content":"first"},
                {"type":"equation_inline","content":"x"},
                {"type":"text","content":"again"}
            ]}
        }))
        .expect("mixed paragraph");
        assert_eq!(paragraph.kind(), "paragraph");
        assert_eq!(paragraph.nested_types(), ["equation_inline", "text"]);
    }
}
