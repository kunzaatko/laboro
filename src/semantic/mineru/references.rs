//! Cross-references resolved within one document.
//!
//! PDF link annotations are not part of MinerU's output, so references are matched by label:
//! equations carry `\tag{N}`, figures and tables a caption starting `Figure N` or `Table N`. Only
//! labels that exist in the document are resolved; everything else is silently ignored.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::document::{Block, Document};

/// At most this many references are kept per chunk.
const MAX_REFERENCES: usize = 8;
/// Referenced text is truncated to this many characters.
const MAX_TEXT_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Equation,
    Figure,
    Table,
}

/// A resolved in-text reference: what the chunk points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Reference {
    /// What is referred to: `equation`, `figure` or `table`.
    pub kind: RefKind,
    /// The object's label, such as `3` for `\tag{3}` or `Figure 3`.
    pub label: String,
    /// 1-based page of the referenced object.
    pub page: u32,
    /// The equation LaTeX or the caption, truncated to 500 characters.
    pub text: String,
}

impl Reference {
    /// One line for the embedded text: `Equation (3): ...`, `Figure 2: ...`, `Table 1: ...`.
    pub(crate) fn line(&self) -> String {
        let text = self.text.split_whitespace().collect::<Vec<_>>().join(" ");
        match self.kind {
            RefKind::Equation => format!("Equation ({}): {text}", self.label),
            RefKind::Figure => format!("Figure {}: {text}", self.label),
            RefKind::Table => format!("Table {}: {text}", self.label),
        }
    }
}

/// A labelled object a block defines.
pub(super) type Defined = (RefKind, String);

pub(super) fn compile(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

/// `\tag{3}`; the `advanced` tier writes `\tag {3}` and `basic` may space the label (`{1 0}`).
static TAG: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"\\tag\*?\s*\{\s*\(?([^})]+?)\)?\s*\}"));
static FIGURE_CAPTION: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r"(?i)^\W*(?:figure|fig\.?)\s*(\d+(?:\.\d+)*)"));
static TABLE_CAPTION: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"(?i)^\W*table\s+(\d+(?:\.\d+)*)"));

static EQUATION_WORD: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r"(?i)\b(?:eqs?\.|equations?)\s*\(\s*([A-Za-z]?\d+(?:\.\d+)*[a-z]?)\s*\)"));
static EQUATION_DOTTED: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"\((\d+\.\d+[a-z]?)\)"));
static EQUATION_PREPOSITION: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r"(?i)\b(?:in|by|from|see|of|and)\s+\((\d+[a-z]?)\)"));
static FIGURE_MENTION: LazyLock<Option<Regex>> =
    LazyLock::new(|| compile(r"(?i)\b(?:figures?|figs?\.)\s*(\d+(?:\.\d+)*)"));
static TABLE_MENTION: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"(?i)\btables?\s+(\d+(?:\.\d+)*)"));

fn first_capture(pattern: &LazyLock<Option<Regex>>, text: &str) -> Option<String> {
    let captures = pattern.as_ref()?.captures(text)?;
    captures.get(1).map(|label| label.as_str().trim().to_owned())
}

/// The labelled objects one block defines, with the text a reference to each shows.
pub(super) fn defined_by(block: &Block) -> Vec<(Defined, String)> {
    match block.block_type.as_str() {
        "equation" => first_capture(&TAG, &block.content)
            .map(|label| label.split_whitespace().collect::<String>())
            .map(|label| ((RefKind::Equation, label), block.content.trim().to_owned()))
            .into_iter()
            .collect(),
        "image" | "chart" | "table" => {
            let (kind, pattern) = if block.block_type == "table" {
                (RefKind::Table, &TABLE_CAPTION)
            } else {
                (RefKind::Figure, &FIGURE_CAPTION)
            };
            block
                .captions
                .iter()
                .filter_map(|caption| {
                    let text = caption.content.trim();
                    first_capture(pattern, text).map(|label| ((kind, label), text.to_owned()))
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Every labelled object of a document: `(kind, label)` to its 1-based page and text. The first
/// definition of a label wins.
pub(super) struct Labels(BTreeMap<Defined, (u32, String)>);

impl Labels {
    pub(super) fn collect(document: &Document) -> Self {
        let mut labels = BTreeMap::new();
        for page in &document.pages {
            for block in &page.blocks {
                for (defined, text) in defined_by(block) {
                    labels.entry(defined).or_insert((page.page_idx + 1, text));
                }
            }
        }
        Self(labels)
    }

    /// The references in `text`, in order of first mention, skipping objects it defines itself.
    pub(super) fn resolve(&self, text: &str, own: &[Defined]) -> Vec<Reference> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let patterns = [
            (RefKind::Equation, &EQUATION_WORD),
            (RefKind::Equation, &EQUATION_DOTTED),
            (RefKind::Equation, &EQUATION_PREPOSITION),
            (RefKind::Figure, &FIGURE_MENTION),
            (RefKind::Table, &TABLE_MENTION),
        ];
        let mut mentions: Vec<(usize, Defined)> = Vec::new();
        for (kind, pattern) in patterns {
            let Some(pattern) = pattern.as_ref() else {
                continue;
            };
            for captures in pattern.captures_iter(text) {
                if let (Some(whole), Some(label)) = (captures.get(0), captures.get(1)) {
                    mentions.push((whole.start(), (kind, label.as_str().to_owned())));
                }
            }
        }
        mentions.sort();
        let mut references: Vec<Reference> = Vec::new();
        for (_, defined) in mentions {
            if own.contains(&defined)
                || references.iter().any(|seen| (seen.kind, &seen.label) == (defined.0, &defined.1))
            {
                continue;
            }
            if let Some((page, object)) = self.0.get(&defined) {
                references.push(Reference {
                    kind: defined.0,
                    label: defined.1,
                    page: *page,
                    text: object.chars().take(MAX_TEXT_CHARS).collect(),
                });
            }
            if references.len() == MAX_REFERENCES {
                break;
            }
        }
        references
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::document::{Note, Page};

    #[test]
    fn patterns_compile() {
        for pattern in [
            &TAG,
            &FIGURE_CAPTION,
            &TABLE_CAPTION,
            &EQUATION_WORD,
            &EQUATION_DOTTED,
            &EQUATION_PREPOSITION,
            &FIGURE_MENTION,
            &TABLE_MENTION,
        ] {
            assert!(pattern.is_some());
        }
    }

    fn block(block_type: &str, content: &str, captions: &[&str]) -> Block {
        Block {
            block_type: block_type.to_owned(),
            content: content.to_owned(),
            level: None,
            bbox: None,
            image_source: None,
            continues_prev: false,
            captions: captions
                .iter()
                .map(|caption| Note {
                    content: (*caption).to_owned(),
                    bbox: None,
                })
                .collect(),
            footnotes: Vec::new(),
        }
    }

    fn labels() -> Labels {
        Labels::collect(&Document {
            producer_version: None,
            pages: vec![
                Page {
                    page_idx: 1,
                    blocks: vec![
                        block("equation", "x = 1 \\tag{3}", &[]),
                        block("equation", "y = 2 \\tag{2.4}", &[]),
                        block("equation", "z = 3", &[]),
                    ],
                },
                Page {
                    page_idx: 4,
                    blocks: vec![
                        block("chart", "", &["(a) left", "FIGURE 2. A long caption"]),
                        block("image", "", &["Fig. 5: Another"]),
                        block("table", "| a |", &["Table 1. Results"]),
                    ],
                },
            ],
        })
    }

    #[test]
    fn labels_come_from_tags_and_caption_starts() {
        let labels = labels();
        let keys: Vec<_> = labels.0.keys().map(|(kind, label)| format!("{kind:?} {label}")).collect();
        assert_eq!(keys, ["Equation 2.4", "Equation 3", "Figure 2", "Figure 5", "Table 1"]);
        assert_eq!(labels.0[&(RefKind::Equation, "3".to_owned())], (2, "x = 1 \\tag{3}".to_owned()));
        assert_eq!(labels.0[&(RefKind::Figure, "2".to_owned())].0, 5);
    }

    #[test]
    fn tags_with_spaces_from_other_tiers_are_labels() {
        for (content, label) in [("x = 1 \\tag {10a}", "10a"), ("x = 1 \\tag {1 0}", "10"), ("x \\tag*{ (2) }", "2")] {
            assert_eq!(
                defined_by(&block("equation", content, &[])),
                [((RefKind::Equation, label.to_owned()), content.to_owned())],
                "{content}"
            );
        }
    }

    fn resolved(text: &str) -> Vec<String> {
        labels().resolve(text, &[]).iter().map(|r| format!("{:?} {} p{}", r.kind, r.label, r.page)).collect()
    }

    #[test]
    fn recognises_the_documented_forms_in_order() {
        assert_eq!(
            resolved("Substituting Eq. (3) into Table 1 and Fig. 5 gives it; see Figure 2 and equation (3)."),
            ["Equation 3 p2", "Table 1 p5", "Figure 5 p5", "Figure 2 p5"]
        );
        assert_eq!(resolved("By (2.4) and from (3) we obtain; also in (7)."), ["Equation 2.4 p2", "Equation 3 p2"]);
        assert_eq!(resolved("The value (3) is small and the bare (3) alone is not a reference."), Vec::<String>::new());
    }

    #[test]
    fn unknown_labels_are_not_recorded_and_own_objects_are_skipped() {
        assert!(resolved("Figure 9, Table 4 and Eq. (8).").is_empty());
        let own = [(RefKind::Equation, "3".to_owned())];
        let refs = labels().resolve("Eq. (3) and Table 1.", &own);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].kind, RefKind::Table);
    }

    #[test]
    fn references_are_capped_and_truncated() {
        let mut document = Document {
            producer_version: None,
            pages: vec![Page {
                page_idx: 0,
                blocks: (1..=12)
                    .map(|n| block("equation", &format!("{} \\tag{{{n}}}", "x".repeat(600)), &[]))
                    .collect(),
            }],
        };
        let all: String = (1..=12).map(|n| format!("Eq. ({n}) ")).collect();
        let refs = Labels::collect(&document).resolve(&all, &[]);
        assert_eq!(refs.len(), MAX_REFERENCES);
        assert_eq!(refs[0].text.chars().count(), MAX_TEXT_CHARS);
        document.pages.clear();
        assert!(Labels::collect(&document).resolve(&all, &[]).is_empty());
    }

    #[test]
    fn reference_lines_follow_the_embed_format() {
        let line = |kind, label: &str, text: &str| {
            Reference {
                kind,
                label: label.to_owned(),
                page: 1,
                text: text.to_owned(),
            }
            .line()
        };
        assert_eq!(line(RefKind::Equation, "3", "x =\n 1"), "Equation (3): x = 1");
        assert_eq!(line(RefKind::Figure, "2", "A plot."), "Figure 2: A plot.");
        assert_eq!(line(RefKind::Table, "1", "Results."), "Table 1: Results.");
    }
}
