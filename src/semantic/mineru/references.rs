//! Cross-references resolved within one document.
//!
//! PDF link annotations are not part of MinerU's output, so references are matched by label:
//! equations carry `\tag{N}`, figures and tables a caption starting `Figure N` or `Table N`. Only
//! labels that exist in the document are resolved; everything else is silently ignored.

use std::collections::BTreeMap;

use lazy_regex::{Lazy, Regex, lazy_regex};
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

/// `\tag{3}`; the `advanced` tier writes `\tag {3}` and `basic` may space the label (`{1 0}`).
static TAG: Lazy<Regex> = lazy_regex!(r"\\tag\*?\s*\{\s*\(?([^})]+?)\)?\s*\}");
static FIGURE_CAPTION: Lazy<Regex> = lazy_regex!(r"(?i)^\W*(?:figure|fig\.?)\s*(\d+(?:\.\d+)*)");
static TABLE_CAPTION: Lazy<Regex> = lazy_regex!(r"(?i)^\W*table\s+(\d+(?:\.\d+)*)");

/// A mention: a word, its first label (an equation's in parentheses or bare), then, for a plural
/// word, more labels after `,`, `and`, `&` or a range dash.
static EQUATION_WORD: Lazy<Regex> = lazy_regex!(
    r"(?i)\b(eqs?\.?|equations?)\s*(?:\(\s*([A-Za-z]?\d+(?:\.\d+)*[a-z]?)\s*\)|([A-Za-z]?\d+(?:\.\d+)*[a-z]?)\b)((?:\s*(?:,\s*(?:and\s+)?|and\s+|&\s*|[-–]\s*)(?:\(\s*[A-Za-z]?\d+(?:\.\d+)*[a-z]?\s*\)|[A-Za-z]?\d+(?:\.\d+)*[a-z]?\b))*)"
);
static EQUATION_DOTTED: Lazy<Regex> = lazy_regex!(r"\((\d+\.\d+[a-z]?)\)");
static EQUATION_PREPOSITION: Lazy<Regex> = lazy_regex!(r"(?i)\b(?:in|by|from|see|of|and)\s+\((\d+[a-z]?)\)");
static FIGURE_MENTION: Lazy<Regex> = lazy_regex!(
    r"(?i)\b(figures?|figs?\.?)\s*(\d+(?:\.\d+)*)()((?:\s*(?:,\s*(?:and\s+)?|and\s+|&\s*|[-–]\s*)\d+(?:\.\d+)*\b)*)"
);
static TABLE_MENTION: Lazy<Regex> =
    lazy_regex!(r"(?i)\b(tables?)\s+(\d+(?:\.\d+)*)()((?:\s*(?:,\s*(?:and\s+)?|and\s+|&\s*|[-–]\s*)\d+(?:\.\d+)*\b)*)");
/// One further label of a list, with the separator before it.
static LIST_ITEM: Lazy<Regex> =
    lazy_regex!(r"(?i)\s*(,\s*(?:and\s+)?|and\s+|&\s*|[-–]\s*)\(?\s*([A-Za-z]?\d+(?:\.\d+)*[a-z]?)\s*\)?");
/// A range `3–5` names at most this many labels.
const MAX_RANGE: u32 = 20;

/// An in-text mention of a labelled object: where it is in the text and what it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Mention {
    /// The byte range of the whole mention (`Tables 1 and 2` for both of its labels).
    pub(super) span: std::ops::Range<usize>,
    pub(super) defined: Defined,
}

/// The labels one match of a word pattern names: the first, and for a plural word (`Tables`,
/// `Figs.`, `Eqs.`) the rest of its list, a range of whole numbers expanded.
fn listed(captures: &regex::Captures<'_>) -> Vec<String> {
    let first = captures.get(2).or_else(|| captures.get(3)).map(|label| label.as_str().trim().to_owned());
    let mut labels: Vec<String> = first.into_iter().collect();
    let plural = captures.get(1).is_some_and(|word| word.as_str().trim_end_matches('.').to_lowercase().ends_with('s'));
    let Some(tail) = captures.get(4).filter(|_| plural) else {
        return labels;
    };
    for item in LIST_ITEM.captures_iter(tail.as_str()) {
        let (Some(separator), Some(label)) = (item.get(1), item.get(2)) else {
            continue;
        };
        let label = label.as_str().to_owned();
        let range = separator.as_str().trim_start().starts_with(['-', '–']);
        let bounds = labels.last().and_then(|from| Some((from.parse::<u32>().ok()?, label.parse::<u32>().ok()?)));
        if let Some((from, to)) = bounds.filter(|(from, to)| range && from < to && to - from <= MAX_RANGE) {
            labels.extend((from + 1..to).map(|number| number.to_string()));
        }
        labels.push(label);
    }
    labels
}

fn first_capture(pattern: &Lazy<Regex>, text: &str) -> Option<String> {
    let captures = pattern.captures(text)?;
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

    /// The mentions in `text` of labelled objects of the document, in text order, every one.
    pub(super) fn mentions(&self, text: &str) -> Vec<Mention> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let mut mentions: Vec<Mention> = Vec::new();
        // An equation number without its letter (`Eq. 10` for (10a) and (10b)) names them all.
        let mut push = |span: std::ops::Range<usize>, kind: RefKind, label: String| {
            let defined = (kind, label);
            if self.0.contains_key(&defined) {
                mentions.push(Mention {
                    span,
                    defined,
                });
            } else if kind == RefKind::Equation && defined.1.ends_with(|c: char| c.is_ascii_digit()) {
                let lettered = self.0.keys().filter(|(other, label)| {
                    *other == kind
                        && label
                            .strip_prefix(defined.1.as_str())
                            .is_some_and(|rest| rest.len() == 1 && rest.chars().all(|c| c.is_ascii_lowercase()))
                });
                for (kind, label) in lettered {
                    mentions.push(Mention {
                        span: span.clone(),
                        defined: (*kind, label.clone()),
                    });
                }
            }
        };
        for (kind, pattern) in
            [(RefKind::Equation, &EQUATION_WORD), (RefKind::Figure, &FIGURE_MENTION), (RefKind::Table, &TABLE_MENTION)]
        {
            for captures in pattern.captures_iter(text) {
                let Some(whole) = captures.get(0) else {
                    continue;
                };
                for label in listed(&captures) {
                    push(whole.range(), kind, label);
                }
            }
        }
        for pattern in [&EQUATION_DOTTED, &EQUATION_PREPOSITION] {
            for captures in pattern.captures_iter(text) {
                if let (Some(whole), Some(label)) = (captures.get(0), captures.get(1)) {
                    push(whole.range(), RefKind::Equation, label.as_str().to_owned());
                }
            }
        }
        mentions.sort_by_key(|mention| mention.span.start);
        // `Eqs. (1) and (2)` names (2) twice: in the list and as `and (2)`.
        mentions.dedup_by(|later, kept| later.defined == kept.defined && later.span.start < kept.span.end);
        mentions
    }

    /// The references in `text`, in order of first mention, skipping objects it defines itself.
    pub(super) fn resolve(&self, text: &str, own: &[Defined]) -> Vec<Reference> {
        let mut references: Vec<Reference> = Vec::new();
        for Mention {
            defined,
            ..
        } in self.mentions(text)
        {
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
    fn plural_words_name_every_listed_label_and_ranges() {
        let document = Document {
            producer_version: None,
            pages: vec![Page {
                page_idx: 0,
                blocks: (1..=5)
                    .flat_map(|n| {
                        [
                            block("table", "| a |", &[&format!("Table {n}.")]),
                            block("image", "", &[&format!("Fig {n}.")]),
                            block("equation", &format!("x \\tag{{{n}}}"), &[]),
                        ]
                    })
                    .collect(),
            }],
        };
        let labels = Labels::collect(&document);
        let named = |text: &str| -> Vec<String> {
            labels
                .mentions(text)
                .iter()
                .map(|mention| format!("{:?} {}", mention.defined.0, mention.defined.1))
                .collect()
        };
        assert_eq!(named("Tables 1 and 2 report it."), ["Table 1", "Table 2"]);
        assert_eq!(
            named("Figs. 2-4 and Figures 1, 3, and 5."),
            ["Figure 2", "Figure 3", "Figure 4", "Figure 1", "Figure 3", "Figure 5"]
        );
        assert_eq!(named("Table 1 and 2 DOF warps"), ["Table 1"], "a singular word names one label");
        assert_eq!(
            named("Fig 3 shows Eq 4; Eqs. (1) and (2) follow."),
            ["Figure 3", "Equation 4", "Equation 1", "Equation 2"]
        );
    }

    #[test]
    fn an_equation_number_without_its_letter_names_the_lettered_equations() {
        let document = Document {
            producer_version: None,
            pages: vec![Page {
                page_idx: 0,
                blocks: vec![block("equation", "a \\tag{10a}", &[]), block("equation", "b \\tag{10b}", &[])],
            }],
        };
        let refs = Labels::collect(&document).resolve("as given in Eq 10", &[]);
        assert_eq!(refs.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["10a", "10b"]);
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
