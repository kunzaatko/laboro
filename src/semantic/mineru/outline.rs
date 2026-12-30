//! The section tree of an extracted document over MinerU's own Markdown.
//!
//! Headings come from `structured_content.json` and are nested the way the chunker nests them
//! ([`units::heading_depth`]), so a chunk's `heading_path` names one section. Text comes from
//! MinerU's `markdown.md`: each block MinerU writes there is anchored to the paragraph that starts
//! with it, and a section's own text, or a page, is the slice of the Markdown between two anchors.
//! The own texts of all sections, in order, are therefore the whole document, and so are the
//! pages. Pure and synchronous.

use std::ops::Range;

use super::document::{Block, Document};
use super::units;

/// Block types MinerU does not write to `markdown.md` (page furniture).
const UNWRITTEN: &[&str] = &["header", "footer", "page_number", "aside_text"];

/// How many paragraphs past the last anchor a block's paragraph is looked for.
const ANCHOR_WINDOW: usize = 12;

/// How far into a paragraph a block's leading text may start (after `## `, `$$`, an HTML
/// wrapper such as MinerU's page-footnote `<small><span …>`).
const ANCHOR_REACH: usize = 200;

/// Characters of a block's leading text that identify its paragraph.
const NEEDLE_CHARS: usize = 24;

/// What a section or the document holds, counted over a whole subtree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// `image` and `chart` blocks with an image file.
    pub(crate) images: usize,
    pub(crate) tables: usize,
    /// Display equations.
    pub(crate) equations: usize,
}

impl Counts {
    fn add(&mut self, other: Self) {
        self.images += other.images;
        self.tables += other.tables;
        self.equations += other.equations;
    }

    fn of(block: &Block) -> Self {
        let image =
            block.image_source.as_deref().is_some_and(|source| !source.is_empty() && !source.starts_with("data:"));
        Self {
            images: usize::from(matches!(block.block_type.as_str(), "image" | "chart") && image),
            tables: usize::from(block.block_type == "table"),
            equations: usize::from(block.block_type == "equation"),
        }
    }
}

/// One section: the text before the first heading (`0`) or a heading with its own text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    /// `0`, `2`, `2.3`: the position in the heading tree.
    pub(crate) position: String,
    /// The printed heading; `None` for section `0`.
    pub(crate) heading: Option<String>,
    /// The headings from the top down to this one, as in a chunk's `heading_path`.
    pub(crate) path: Vec<String>,
    /// Nesting depth in the tree, 0 for a top-level section.
    pub(crate) level: usize,
    /// Byte range of the section's own text in the Markdown (to the next heading).
    pub(crate) own: Range<usize>,
    /// Byte offset where the section with its subsections ends.
    pub(crate) end: usize,
    /// First and last 1-based page of the section with its subsections.
    pub(crate) pages: Option<(u32, u32)>,
    /// Images, tables and equations of the section with its subsections.
    pub(crate) counts: Counts,
    /// Indexes of the subsections in [`Outline::sections`].
    pub(crate) children: Vec<usize>,
}

impl Section {
    /// Byte range of the section with its subsections.
    pub(crate) fn whole(&self) -> Range<usize> {
        self.own.start..self.end
    }
}

/// The section tree and page spans of one document's Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outline {
    /// Sections in document order (section `0` first when it has text); a parent precedes its
    /// subsections.
    pub(crate) sections: Vec<Section>,
    /// Byte range of each page (index 0 is page 1); empty for a page without written blocks.
    pub(crate) pages: Vec<Range<usize>>,
    /// Images, tables and equations of the whole document.
    pub(crate) counts: Counts,
    /// Figures, charts and tables in document order.
    pub(crate) figures: Vec<Figure>,
}

/// A figure, chart or table of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Figure {
    /// MinerU's block type: `image`, `chart` or `table`.
    pub(crate) kind: String,
    /// 1-based page.
    pub(crate) page: u32,
    /// The captions, joined by a space; empty when it has none.
    pub(crate) caption: String,
    /// The image path in the result ZIP (`images/…`), when it has one.
    pub(crate) image: Option<String>,
}

impl Outline {
    /// The section at `position`.
    pub(crate) fn section(&self, position: &str) -> Option<&Section> {
        self.sections.iter().find(|section| section.position == position)
    }

    /// The top-level sections (section `0` included).
    #[cfg(test)]
    pub(crate) fn roots(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|section| section.level == 0)
    }

    /// Pages `start..=end` (1-based) of `markdown`, the Markdown the outline was built over;
    /// empty when they hold no written block, `None` when a page is not in the document.
    pub(crate) fn pages_text(&self, markdown: &str, start: u32, end: u32) -> Option<String> {
        let in_range = |page: u32| page >= 1 && (page as usize) <= self.pages.len();
        if !in_range(start) || !in_range(end) || start > end {
            return None;
        }
        Some(
            self.pages
                .iter()
                .skip(start as usize - 1)
                .take((end - start) as usize + 1)
                .filter_map(|range| markdown.get(range.clone()))
                .collect(),
        )
    }

    /// The section a chunk with `heading_path` starting on `page` belongs to: the section with that
    /// path, the one holding `page` when several have it.
    pub(crate) fn section_of(&self, heading_path: &[String], page: Option<u32>) -> Option<&Section> {
        let mut candidates = self.sections.iter().filter(|section| section.path == heading_path);
        let first = candidates.next()?;
        let holds =
            |section: &&Section| page.zip(section.pages).is_some_and(|(page, (from, to))| (from..=to).contains(&page));
        Some(std::iter::once(first).chain(candidates).find(holds).unwrap_or(first))
    }
}

/// Byte offsets where the Markdown's paragraphs (separated by blank lines) start.
fn paragraph_starts(markdown: &str) -> Vec<usize> {
    std::iter::once(0).chain(markdown.match_indices("\n\n").map(|(index, _)| index + 2)).collect()
}

/// The leading texts that identify a block's paragraph, most specific first.
fn needles(block: &Block) -> Vec<String> {
    let lead = |text: &str| text.trim().chars().take(NEEDLE_CHARS).collect::<String>();
    let image = block.image_source.as_deref().filter(|source| !source.is_empty() && !source.starts_with("data:"));
    let content = match block.block_type.as_str() {
        "doc_title" | "paragraph_title" => lead(block.content.trim().trim_start_matches('#')),
        _ => lead(&block.content),
    };
    let mut out = Vec::new();
    match block.block_type.as_str() {
        "image" | "chart" if image.is_some() => out.extend(image.map(str::to_owned)),
        // MinerU writes a table's caption above it.
        "table" => {
            out.extend(block.captions.iter().map(|caption| lead(&caption.content)).find(|text| !text.is_empty()))
        }
        _ => {}
    }
    out.push(content);
    out.extend(image.map(str::to_owned));
    out.retain(|needle| !needle.is_empty());
    out
}

/// Builds the outline of `document` over its Markdown `markdown` (MinerU's `markdown.md`, possibly
/// with rewritten image links).
pub(crate) fn build(document: &Document, markdown: &str) -> Outline {
    let starts = paragraph_starts(markdown);
    let paragraph = |index: usize| {
        let start = starts.get(index).copied().unwrap_or(markdown.len());
        let end = starts.get(index + 1).map_or(markdown.len(), |next| next - 2);
        markdown.get(start..end).unwrap_or_default()
    };
    let page_count = document.pages.iter().map(|page| page.page_idx as usize + 1).max().unwrap_or(0);
    let mut page_starts: Vec<Option<usize>> = vec![None; page_count];
    let mut sections: Vec<Section> = vec![Section {
        position: "0".to_owned(),
        heading: None,
        path: Vec::new(),
        level: 0,
        own: 0..0,
        end: 0,
        pages: None,
        counts: Counts::default(),
        children: Vec::new(),
    }];
    // `(depth, section index)` of the open headings, as the chunker keeps them.
    let mut open: Vec<(u8, usize)> = Vec::new();
    let mut current = 0;
    let mut cursor = 0;
    let mut counts = Counts::default();
    let mut figures = Vec::new();
    for page in &document.pages {
        let number = page.page_idx + 1;
        for block in &page.blocks {
            if UNWRITTEN.contains(&block.block_type.as_str()) {
                continue;
            }
            let anchor = (!block.continues_prev)
                .then(|| {
                    let wanted = needles(block);
                    (cursor..starts.len().min(cursor + ANCHOR_WINDOW)).find(|index| {
                        let text = paragraph(*index);
                        wanted.iter().any(|needle| text.find(needle.as_str()).is_some_and(|at| at <= ANCHOR_REACH))
                    })
                })
                .flatten();
            if let Some(index) = anchor {
                cursor = index + 1;
                let slot = page_starts.get_mut(page.page_idx as usize);
                if let Some(slot @ None) = slot {
                    *slot = starts.get(index).copied();
                }
            }
            match block.block_type.as_str() {
                "doc_title" => open.clear(),
                "paragraph_title" => {
                    let heading = units::clean_heading(&block.content);
                    if let (Some(index), false) = (anchor, heading.is_empty()) {
                        let depth = units::heading_depth(&heading, block.level);
                        while open.last().is_some_and(|(open_depth, _)| *open_depth >= depth) {
                            open.pop();
                        }
                        let parent = open.last().map(|(_, parent)| *parent);
                        let siblings = match parent {
                            Some(parent) => sections.get(parent).map_or(0, |parent| parent.children.len()),
                            None => sections.iter().skip(1).filter(|section| section.level == 0).count(),
                        };
                        let (position, mut path) = match parent.and_then(|parent| sections.get(parent)) {
                            Some(parent) => (format!("{}.{}", parent.position, siblings + 1), parent.path.clone()),
                            None => ((siblings + 1).to_string(), Vec::new()),
                        };
                        path.push(heading.clone());
                        let start = starts.get(index).copied().unwrap_or(markdown.len());
                        let created = sections.len();
                        sections.push(Section {
                            position,
                            heading: Some(heading),
                            path,
                            level: open.len(),
                            own: start..start,
                            end: start,
                            pages: None,
                            counts: Counts::default(),
                            children: Vec::new(),
                        });
                        if let Some(parent) = parent.and_then(|parent| sections.get_mut(parent)) {
                            parent.children.push(created);
                        }
                        open.push((depth, created));
                        current = created;
                    }
                }
                _ => {}
            }
            if matches!(block.block_type.as_str(), "image" | "chart" | "table") {
                let captions = block.captions.iter().map(|caption| caption.content.trim());
                figures.push(Figure {
                    kind: block.block_type.clone(),
                    page: number,
                    caption: captions.filter(|caption| !caption.is_empty()).collect::<Vec<_>>().join(" "),
                    image: block
                        .image_source
                        .clone()
                        .filter(|source| !source.is_empty() && !source.starts_with("data:")),
                });
            }
            let block_counts = Counts::of(block);
            counts.add(block_counts);
            if let Some(section) = sections.get_mut(current) {
                section.counts.add(block_counts);
                section.pages = Some(section.pages.map_or((number, number), |(from, _)| (from, number)));
            }
        }
    }
    // Own text runs to the next section's start; section 0 starts at the beginning.
    let next_starts: Vec<usize> =
        sections.iter().skip(1).map(|section| section.own.start).chain(std::iter::once(markdown.len())).collect();
    for (section, end) in sections.iter_mut().zip(next_starts) {
        section.own.end = end;
    }
    // Subtrees: a section ends where its last descendant ends; pages and counts accumulate upwards.
    for index in (0..sections.len()).rev() {
        let children = sections.get(index).map(|section| section.children.clone()).unwrap_or_default();
        let mut end = sections.get(index).map_or(0, |section| section.own.end);
        let mut counts = Counts::default();
        let mut pages: Option<(u32, u32)> = sections.get(index).and_then(|section| section.pages);
        for child in children.iter().filter_map(|child| sections.get(*child)) {
            end = end.max(child.end);
            counts.add(child.counts);
            pages = match (pages, child.pages) {
                (Some((from, to)), Some((child_from, child_to))) => Some((from.min(child_from), to.max(child_to))),
                (pages, child) => pages.or(child),
            };
        }
        if let Some(section) = sections.get_mut(index) {
            section.end = end;
            section.counts.add(counts);
            section.pages = pages;
        }
    }
    if sections
        .first()
        .is_some_and(|preamble| markdown.get(preamble.own.clone()).is_none_or(|text| text.trim().is_empty()))
    {
        // No text before the first heading: section 0 does not exist, and the first heading's
        // section takes over its (blank) bytes so the sections still cover the document.
        sections.remove(0);
        for section in &mut sections {
            section.children.iter_mut().for_each(|child| *child -= 1);
        }
        if let Some(first) = sections.first_mut() {
            first.own.start = 0;
        }
    }
    Outline {
        pages: page_ranges(&page_starts, markdown.len()),
        sections,
        counts,
        figures,
    }
}

/// Each page runs from its first anchored block to the next anchored page; the first anchored page
/// starts at the beginning. Pages without an anchor are empty.
fn page_ranges(starts: &[Option<usize>], len: usize) -> Vec<Range<usize>> {
    let mut seen_first = false;
    let mut out: Vec<Range<usize>> = Vec::with_capacity(starts.len());
    for (index, start) in starts.iter().enumerate() {
        let Some(start) = *start else {
            out.push(0..0);
            continue;
        };
        let start = if seen_first {
            start
        } else {
            0
        };
        seen_first = true;
        let end = starts.iter().skip(index + 1).flatten().next().copied().unwrap_or(len);
        out.push(start..end.max(start));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::chunker::{ChunkingConfig, chunk_document};
    use crate::semantic::mineru::document;

    /// A standard-tier MinerU 4.4.6 result, cut after page 7: Aydın et al., "An LED-Based structured
    /// illumination microscope using a digital micromirror device and GPU accelerated image
    /// reconstruction", PLOS ONE 17(9): e0273990 (2022), CC BY 4.0.
    const STRUCTURED: &[u8] = include_bytes!("fixtures/standard_structured_content.json");
    const MARKDOWN: &str = include_str!("fixtures/standard_markdown.md");

    fn fixture() -> (Document, Outline) {
        let parsed = document::parse(STRUCTURED).expect("fixture parses");
        let outline = build(&parsed, MARKDOWN);
        (parsed, outline)
    }

    fn slice(range: &Range<usize>) -> &'static str {
        MARKDOWN.get(range.clone()).expect("a char boundary")
    }

    #[test]
    fn sections_follow_the_headings_and_cover_the_document() {
        let (_, outline) = fixture();
        let positions: Vec<(&str, Option<&str>)> =
            outline.sections.iter().map(|section| (section.position.as_str(), section.heading.as_deref())).collect();
        assert_eq!(
            positions[..8],
            [
                ("0", None),
                ("1", Some("OPEN ACCESS")),
                ("2", Some("Abstract")),
                ("3", Some("1 Introduction")),
                ("4", Some("2 Theory of structured illumination microscopy")),
                ("5", Some("3 Experimental setup")),
                ("6", Some("4 Estimation of the experimental parameters and SIM reconstruction")),
                ("6.1", Some("4.1 Estimation of experimental phase shift")),
            ]
        );
        // The own texts, in order, are the document; so are the pages.
        let own: String = outline.sections.iter().map(|section| slice(&section.own)).collect();
        assert_eq!(own, MARKDOWN);
        let pages: String = outline.pages.iter().map(slice).collect();
        assert_eq!(pages, MARKDOWN);
        assert_eq!(outline.pages.len(), 7);
        // Every section's own text starts with its heading's paragraph.
        for section in outline.sections.iter().skip(1) {
            let text = slice(&section.own);
            let heading = section.heading.as_deref().unwrap_or_default();
            assert!(text.starts_with('#') && text.contains(heading), "{}: {text:.60}", section.position);
        }
        let parent = outline.section("6").expect("section 6");
        assert_eq!(parent.whole(), parent.own.start..outline.section("6.1").expect("6.1").end);
        assert_eq!(parent.children.len(), 1);
    }

    #[test]
    fn counts_and_pages_accumulate_over_subtrees() {
        let (parsed, outline) = fixture();
        let images = parsed
            .pages
            .iter()
            .flat_map(|page| &page.blocks)
            .filter(|block| matches!(block.block_type.as_str(), "image" | "chart") && block.image_source.is_some())
            .count();
        assert_eq!(outline.counts.images, images);
        let roots: Counts = outline.roots().fold(Counts::default(), |mut sum, section| {
            sum.add(section.counts);
            sum
        });
        assert_eq!(roots, outline.counts, "the top-level sections hold everything");
        let theory = outline.section("4").expect("section 4");
        assert_eq!(theory.pages, Some((3, 6)));
        assert!(theory.counts.equations > 5);
        assert_eq!(outline.section("0").and_then(|section| section.pages), Some((1, 1)));
    }

    #[test]
    fn every_chunk_heading_path_names_a_section() {
        let (parsed, outline) = fixture();
        for chunk in chunk_document(&parsed, &ChunkingConfig::default()) {
            let section = outline.section_of(&chunk.heading_path, chunk.pages.first().copied());
            let section = section.unwrap_or_else(|| panic!("no section for {:?}", chunk.heading_path));
            assert_eq!(section.path, chunk.heading_path);
        }
    }

    #[test]
    fn duplicate_paths_are_told_apart_by_page() {
        let markdown = "## Notes\n\nfirst\n\n## Notes\n\nsecond";
        let block = |block_type: &str, content: &str| Block {
            block_type: block_type.to_owned(),
            content: content.to_owned(),
            level: Some(2),
            bbox: None,
            image_source: None,
            continues_prev: false,
            captions: Vec::new(),
            footnotes: Vec::new(),
        };
        let page = |page_idx, blocks| document::Page {
            page_idx,
            blocks,
        };
        let parsed = Document {
            producer_version: None,
            pages: vec![
                page(0, vec![block("paragraph_title", "Notes"), block("text", "first")]),
                page(1, vec![block("paragraph_title", "Notes"), block("text", "second")]),
            ],
        };
        let outline = build(&parsed, markdown);
        let path = ["Notes".to_owned()];
        assert_eq!(outline.section_of(&path, Some(2)).map(|section| section.position.as_str()), Some("2"));
        assert_eq!(outline.section_of(&path, Some(1)).map(|section| section.position.as_str()), Some("1"));
        assert!(outline.section("0").is_none(), "no text before the first heading");
        assert_eq!(slice_of(markdown, &outline.pages[1]), "## Notes\n\nsecond");
    }

    fn slice_of<'a>(markdown: &'a str, range: &Range<usize>) -> &'a str {
        markdown.get(range.clone()).unwrap_or_default()
    }
}
