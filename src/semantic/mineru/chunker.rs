//! Structure-aware chunker over parsed MinerU blocks.
//!
//! Two pure, synchronous passes. [`units`] applies the element policy and turns blocks into
//! atomic units (paragraphs, equation groups, statements, lists, tables, figures, code) grouped
//! by section. This module then packs the units of each section into chunks by size and resolves
//! cross-references. Chunks never span a section boundary and the output is deterministic for a
//! given input, [`ChunkingConfig`] and [`CHUNKER_VERSION`].

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::document::Document;
use super::references::{Defined, Labels, RefKind, Reference};
pub(crate) use super::units::UNIT_SEPARATOR;
use super::units::{self, Kind, Meta, Section};

/// Bumped whenever chunk boundaries or chunk contents change.
pub(crate) const CHUNKER_VERSION: &str = "8";

/// What to do with bibliography blocks (`ref_text` and sections under a bibliography heading).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BibliographyPolicy {
    /// Keep them, flagged with `chunk.bibliography`.
    #[default]
    Flag,
    Drop,
}

/// Resolved `[chunking]` settings. Sizes are in characters (about four per token).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ChunkingConfig {
    /// Block types discarded before chunking.
    pub(crate) drop: Vec<String>,
    pub(crate) bibliography: BibliographyPolicy,
    /// A chunk grows until adding the next unit would exceed this.
    pub(crate) target_chars: usize,
    /// A unit longer than this is split.
    pub(crate) max_chars: usize,
    /// A section's last chunk shorter than this is merged into the previous one when it fits.
    pub(crate) min_chars: usize,
}

impl Default for ChunkingConfig {
    fn default() -> Self {
        Self {
            drop: ["header", "footer", "page_number", "aside_text", "index"].map(str::to_owned).to_vec(),
            bibliography: BibliographyPolicy::Flag,
            target_chars: 1600,
            max_chars: 3200,
            min_chars: 300,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChunkBox {
    /// 1-based page number.
    pub(crate) page: u32,
    pub(crate) bbox: [f64; 4],
}

/// One piece of a chunk's text and the MinerU block type it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChunkPart {
    pub(crate) block_type: String,
    pub(crate) text: String,
}

/// One unit of a chunk (a paragraph, an equation group, a list, a table, ...) as typed parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChunkUnit {
    /// Joins the parts.
    pub(crate) sep: &'static str,
    pub(crate) parts: Vec<ChunkPart>,
    /// The block (unit) it is, or is a piece of: a [`Block::id`].
    pub(crate) origin: usize,
}

impl ChunkUnit {
    /// The parts whose block type `keep` accepts, joined by the separator; `None` when none is.
    fn text_where(&self, keep: &impl Fn(&str) -> bool) -> Option<String> {
        let parts: Vec<&str> =
            self.parts.iter().filter(|part| keep(&part.block_type)).map(|part| part.text.as_str()).collect();
        (!parts.is_empty()).then(|| parts.join(self.sep))
    }
}

/// One display-equation run, figure or table of a document: the element points' source. Built by
/// the chunker from the same blocks as its units, so an element and the chunk holding it agree.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Element {
    pub(crate) kind: RefKind,
    /// The equation tags of a run, or the `Figure N`/`Table N` number of a caption, as references
    /// use them (without parentheses); empty when unnumbered.
    pub(crate) labels: Vec<String>,
    /// The LaTeX of an equation run, one block per line; the captions (and footnotes) of a figure;
    /// a table's caption, Markdown rows and footnotes. Never empty.
    pub(crate) content: String,
    /// What the element starts with in its chunk's text: `$$LaTeX$$` of a run's first block, or
    /// the first line of a figure's or table's content.
    pub(crate) anchor: String,
    /// The text just before the element in its section's blocks (its own block, else the block
    /// before), from the last sentence boundary, at most [`PRECEDING_CHARS`] characters; empty at
    /// the start of a section. Independent of chunk sizes.
    pub(crate) preceding: String,
    /// The result-ZIP entry of its image, when it has one.
    pub(crate) image: Option<String>,
    /// 1-based page.
    pub(crate) page: u32,
    pub(crate) bbox: Option<[f64; 4]>,
    /// 0-based index among the document's elements.
    pub(crate) ordinal: usize,
    /// The [`Block::id`] of the block that holds it.
    pub(crate) block: usize,
    /// The ordinal of the chunk that holds it: the chunk where it stands (the first one, for a
    /// split table), or, for a figure or table mentioned in exactly one chunk, that chunk.
    pub(crate) chunk_ordinal: usize,
    /// The text around its in-text mentions: per mention, the sentence that mentions it and the
    /// next one, at most [`MENTION_CHARS`] characters; at most [`MENTIONS`], in document order.
    pub(crate) mentions: Vec<String>,
    /// LLM-written description; set by enrichment, never by the chunker.
    pub(crate) description: Option<String>,
}

/// The longest [`Element::preceding`], in characters.
pub(crate) const PRECEDING_CHARS: usize = 300;
/// The most [`Element::mentions`] an element keeps.
pub(crate) const MENTIONS: usize = 3;
/// The longest of [`Element::mentions`], in characters.
pub(crate) const MENTION_CHARS: usize = 400;

impl Element {
    /// The heading of the element: `Equation (3)`, `Equations (3), (4)`, `Figure 2`, `Table 1`, or
    /// the kind alone.
    pub(crate) fn heading(&self) -> String {
        let numbers = |open: &str, close: &str| {
            self.labels.iter().map(|label| format!("{open}{label}{close}")).collect::<Vec<_>>().join(", ")
        };
        match (self.kind, self.labels.len()) {
            (RefKind::Equation, 0) => "Equation".to_owned(),
            (RefKind::Equation, 1) => format!("Equation {}", numbers("(", ")")),
            (RefKind::Equation, _) => format!("Equations {}", numbers("(", ")")),
            (RefKind::Figure, 0) => "Figure".to_owned(),
            (RefKind::Figure, _) => format!("Figure {}", numbers("", "")),
            (RefKind::Table, 0) => "Table".to_owned(),
            (RefKind::Table, _) => format!("Table {}", numbers("", "")),
        }
    }
}

/// The text of `text` before `anchor`, from the last paragraph and sentence boundary, at most
/// [`PRECEDING_CHARS`] characters (cut at a word); empty when `anchor` is not in `text` or starts it.
/// The text before `anchor` in the blocks of `section`: the block `block` up to `anchor`, after the
/// block before it unless that is a table, figure, code or bibliography.
fn preceding_in(section: &Section, block: usize, anchor: &str) -> String {
    let text = |unit: &units::Unit| unit.whole().text_where(&|_| true).unwrap_or_default();
    let Some(at) = section.units.iter().position(|unit| unit.id == block) else {
        return String::new();
    };
    let own = text(&section.units[at]);
    let Some(offset) = own.find(anchor).filter(|_| !anchor.is_empty()) else {
        return String::new();
    };
    let prose =
        |unit: &&units::Unit| !matches!(unit.kind, Kind::Table | Kind::Figure | Kind::Code) && !unit.bibliography;
    let before = match at.checked_sub(1).map(|previous| &section.units[previous]).filter(prose) {
        Some(previous) => format!("{}{UNIT_SEPARATOR}{}", text(previous), &own[..offset]),
        None => own[..offset].to_owned(),
    };
    preceding_text(&before)
}

/// The last sentence of the last paragraph of `before`, cut to [`PRECEDING_CHARS`].
fn preceding_text(before: &str) -> String {
    let before = before.trim_end();
    let paragraph = before.rsplit(UNIT_SEPARATOR).next().unwrap_or_default();
    let sentence = sentences(paragraph).last().copied().unwrap_or_default().trim();
    let count = sentence.chars().count();
    if count <= PRECEDING_CHARS {
        return sentence.to_owned();
    }
    let start = sentence.char_indices().nth(count - PRECEDING_CHARS).map_or(0, |(index, _)| index);
    let tail = &sentence[start..];
    // Start at a word: drop the cut word unless the cut fell on a space.
    match tail.split_once(char::is_whitespace) {
        Some((_, rest)) if !sentence[..start].ends_with(char::is_whitespace) => rest.trim_start().to_owned(),
        _ => tail.trim_start().to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chunk {
    pub(crate) text: String,
    pub(crate) heading_path: Vec<String>,
    /// 1-based, sorted, unique.
    pub(crate) pages: Vec<u32>,
    pub(crate) block_types: Vec<String>,
    pub(crate) boxes: Vec<ChunkBox>,
    /// `image_source` entries that are ZIP paths (data URIs excluded).
    pub(crate) images: Vec<String>,
    /// 0-based index within the document.
    pub(crate) ordinal: usize,
    /// Its section: an index into [`Paper::sections`].
    pub(crate) section: usize,
    /// The chunk belongs to a bibliography: a `ref_text` block, or a bibliography heading.
    pub(crate) bibliography: bool,
    /// The chunk is front matter (title, authors, affiliations, journal notes before the body).
    pub(crate) front_matter: bool,
    /// Equations, figures and tables the text refers to, resolved within the document.
    pub(crate) references: Vec<Reference>,
    /// LLM-written situating text; set by enrichment, never by the chunker.
    pub(crate) enrichment: Option<String>,
    /// The units `text` is made of, with the block type of every part: `text` is their texts
    /// joined by [`UNIT_SEPARATOR`].
    pub(crate) units: Vec<ChunkUnit>,
    /// The display equations, figures and tables the chunk holds (first met in this chunk).
    pub(crate) elements: Vec<Element>,
}

impl Chunk {
    /// The content of the parts whose block type is in `blocks`, in chunk order; the whole `text`
    /// when `blocks` is `None`. `None` when nothing is selected.
    pub(crate) fn selected_text(&self, blocks: Option<&[String]>) -> Option<String> {
        let Some(blocks) = blocks else {
            return (!self.text.is_empty()).then(|| self.text.clone());
        };
        let keep = |block_type: &str| blocks.iter().any(|block| block == block_type);
        let units: Vec<String> = self.units.iter().filter_map(|unit| unit.text_where(&keep)).collect();
        (!units.is_empty()).then(|| units.join(UNIT_SEPARATOR))
    }
}

/// Where `element` is in `text`: its run's `$$…$$` blocks, or its captions or table; `None` when
/// the text does not hold all of it (the first piece of a split table).
pub(crate) fn element_range(text: &str, element: &Element) -> Option<Range<usize>> {
    let start = text.find(&element.anchor).filter(|_| !element.anchor.is_empty())?;
    let rest = &text[start..];
    if element.kind != RefKind::Equation {
        return rest.starts_with(&element.content).then(|| start..start + element.content.len());
    }
    // A run is one `$$…$$` block per equation, separated like units; its content is their
    // LaTeX, one block per line.
    let mut latex = String::new();
    let mut end = start;
    for block in rest.split(UNIT_SEPARATOR) {
        let inner = block.strip_prefix("$$").and_then(|block| block.strip_suffix("$$"))?;
        if !latex.is_empty() {
            latex.push('\n');
            end += UNIT_SEPARATOR.len();
        }
        latex.push_str(inner);
        end += block.len();
        if latex == element.content {
            return Some(start..end);
        }
        if !element.content.starts_with(&latex) {
            return None;
        }
    }
    None
}

/// A chunked paper: its chunks, and its sections as blocks, which enrichment windows are cut from.
#[derive(Debug, Clone)]
pub(crate) struct Paper {
    pub(crate) chunks: Vec<Chunk>,
    pub(crate) sections: Vec<SectionBlocks>,
}

/// One section's blocks in document order, after placement; independent of the chunk sizes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SectionBlocks {
    pub(crate) path: Vec<String>,
    pub(crate) bibliography: bool,
    pub(crate) front_matter: bool,
    pub(crate) blocks: Vec<Block>,
}

/// One unit (paragraph, equation group, list, table, figure, ...) as text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub(crate) id: usize,
    pub(crate) text: String,
    pub(crate) bibliography: bool,
}

/// The paragraphs (unit, index) mentioning an element, and the windows around the mentions.
type Sites = (Vec<(usize, usize)>, Vec<String>);

/// Chunks a parsed document.
pub(crate) fn chunk_document(document: &Document, config: &ChunkingConfig) -> Vec<Chunk> {
    chunk_paper(document, config).chunks
}

/// Chunks a parsed document and keeps its sections as blocks.
pub(crate) fn chunk_paper(document: &Document, config: &ChunkingConfig) -> Paper {
    let document = units::normalize(document, config);
    let labels = Labels::collect(&document);
    let mut sections = units::build_sections(&document, config);
    place(&mut sections, &labels);
    let (chunks, _) = build_chunks(&sections, &labels, config);
    let sections = sections
        .iter()
        .map(|section| SectionBlocks {
            path: section.path.clone(),
            bibliography: section.bibliography,
            front_matter: section.front_matter,
            blocks: section
                .units
                .iter()
                .map(|unit| Block {
                    id: unit.id,
                    text: unit.whole().text_where(&|_| true).unwrap_or_default(),
                    bibliography: unit.bibliography,
                })
                .collect(),
        })
        .collect();
    Paper {
        chunks,
        sections,
    }
}

/// The chunks of `sections`, and per chunk the table or figure it is (a piece of): its section and
/// unit.
pub(super) fn build_chunks(
    sections: &[Section],
    labels: &Labels,
    config: &ChunkingConfig,
) -> (Vec<Chunk>, Vec<Option<(usize, usize)>>) {
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut floats: Vec<Option<(usize, usize)>> = Vec::new();
    let mut seen: Vec<Element> = Vec::new();
    for (section_index, section) in sections.iter().enumerate() {
        for packed in pack(section, config) {
            let text = packed
                .units
                .iter()
                .map(|unit| unit.text_where(&|_| true).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(UNIT_SEPARATOR);
            let bibliography = packed.bibliography || section.bibliography;
            let mut elements = Vec::new();
            for element in packed.meta.elements {
                // Bibliography chunks hold no elements.
                if !bibliography && !seen.contains(&element) {
                    seen.push(element.clone());
                    elements.push(Element {
                        ordinal: seen.len() - 1,
                        chunk_ordinal: chunks.len(),
                        preceding: preceding_in(section, element.block, &element.anchor),
                        ..element
                    });
                }
            }
            let references = labels.resolve(&text, &packed.meta.defines);
            floats.push(packed.float.map(|unit| (section_index, unit)));
            chunks.push(Chunk {
                text,
                heading_path: section.path.clone(),
                pages: packed.meta.pages,
                block_types: packed.meta.block_types,
                boxes: packed.meta.boxes,
                images: packed.meta.images,
                ordinal: chunks.len(),
                section: section_index,
                bibliography,
                front_matter: section.front_matter,
                references,
                enrichment: None,
                units: packed.units,
                elements,
            });
        }
    }
    (chunks, floats)
}

/// Sets every element's [`Element::mentions`] and places each figure or table mentioned in exactly
/// one paragraph of body text (not a table, figure or bibliography; a paragraph counts once) right
/// after the unit holding that paragraph, glued to it. Equations, and floats mentioned in no or
/// several paragraphs, stay where they stand.
fn place(sections: &mut [Section], labels: &Labels) {
    // Every label's element: its unit and its index there.
    let mut by_label: BTreeMap<Defined, (usize, usize)> = BTreeMap::new();
    for unit in sections.iter().flat_map(|section| &section.units) {
        for (position, element) in unit.meta.elements.iter().enumerate() {
            for label in &element.labels {
                by_label.entry((element.kind, label.clone())).or_insert((unit.id, position));
            }
        }
    }
    // Per element (unit, position): the paragraphs (unit, index) mentioning it and the windows
    // around the mentions.
    let mut sites: BTreeMap<(usize, usize), Sites> = BTreeMap::new();
    for section in sections.iter().filter(|section| !section.bibliography) {
        for unit in section.units.iter().filter(|unit| !unit.bibliography && !unit.kind.is_solo()) {
            let text = unit.text();
            // Display equations are their own paragraphs; a tag in their LaTeX is no mention.
            for (index, paragraph) in text.split(UNIT_SEPARATOR).enumerate() {
                if paragraph.starts_with("$$") {
                    continue;
                }
                for mention in labels.mentions(paragraph) {
                    let Some(at) = by_label.get(&mention.defined) else {
                        continue;
                    };
                    let (mentioning, windows) = sites.entry(*at).or_default();
                    if !mentioning.contains(&(unit.id, index)) {
                        mentioning.push((unit.id, index));
                    }
                    let window = mention_window(paragraph, mention.span);
                    if windows.len() < MENTIONS && !windows.iter().any(|kept| kept.contains(&window)) {
                        windows.push(window);
                    }
                }
            }
        }
    }
    // The unit each float goes after: the one all its elements are mentioned in, once each.
    let mut targets: BTreeMap<usize, usize> = BTreeMap::new();
    for section in sections.iter_mut() {
        for unit in &mut section.units {
            let mut target: Option<Option<usize>> = None;
            for (position, element) in unit.meta.elements.iter_mut().enumerate() {
                let site = sites.get(&(unit.id, position));
                if let Some((_, windows)) = site {
                    element.mentions.clone_from(windows);
                }
                let only = site.and_then(|(mentioning, _)| match mentioning.as_slice() {
                    [(paragraph_unit, _)] => Some(*paragraph_unit),
                    _ => None,
                });
                target = Some(match target {
                    None => only,
                    Some(previous) => previous.filter(|_| previous == only),
                });
            }
            if unit.kind.is_solo()
                && !section.bibliography
                && !unit.bibliography
                && let Some(Some(target)) = target
            {
                targets.insert(unit.id, target);
            }
        }
    }
    if targets.is_empty() {
        return;
    }
    let mut moving: BTreeMap<usize, Vec<units::Unit>> = BTreeMap::new();
    for section in sections.iter_mut() {
        let units = std::mem::take(&mut section.units);
        for mut unit in units {
            match targets.get(&unit.id) {
                Some(target) => {
                    unit.glued = true;
                    moving.entry(*target).or_default().push(unit);
                }
                None => section.units.push(unit),
            }
        }
    }
    for section in sections.iter_mut() {
        let units = std::mem::take(&mut section.units);
        for unit in units {
            let id = unit.id;
            section.units.push(unit);
            section.units.extend(moving.remove(&id).unwrap_or_default());
        }
    }
}

/// The sentence of `paragraph` that holds the mention at `span` and the next one when both fit
/// [`MENTION_CHARS`]; a longer sentence is cut at words around the mention.
pub(super) fn mention_window(paragraph: &str, span: Range<usize>) -> String {
    let mut bounds: Vec<Range<usize>> = Vec::new();
    for sentence in sentences(paragraph) {
        let start = bounds.last().map_or(0, |last| last.end);
        bounds.push(start..start + sentence.len());
    }
    let first = bounds.iter().position(|bound| bound.contains(&span.start)).unwrap_or(0);
    let last = bounds.iter().position(|bound| span.end <= bound.end).unwrap_or(first).max(first);
    let (start, mut end) = (bounds[first].start, bounds[last].end);
    if let Some(next) = bounds.get(last + 1)
        && paragraph[start..next.end].trim().chars().count() <= MENTION_CHARS
    {
        end = next.end;
    }
    let window = paragraph[start..end].trim();
    if window.chars().count() <= MENTION_CHARS {
        return window.to_owned();
    }
    clip(paragraph, span.start, MENTION_CHARS)
}

/// At most `limit` characters of `text` around byte `focus`, cut at whitespace, with `…` where
/// text is left out.
pub(crate) fn clip(text: &str, focus: usize, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.trim().to_owned();
    }
    let centre = text[..focus.min(text.len())].chars().count();
    let first = centre.saturating_sub(limit / 2).min(total - limit);
    let byte = |chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(index, _)| index);
    let (start, end) = (byte(first), byte(first + limit));
    let mut kept = &text[start..end];
    if start > 0 && !text[..start].ends_with(char::is_whitespace) {
        kept = kept.split_once(char::is_whitespace).map_or("", |(_, rest)| rest);
    }
    if end < text.len() && !text[end..].starts_with(char::is_whitespace) {
        kept = kept.rsplit_once(char::is_whitespace).map_or("", |(head, _)| head);
    }
    let (open, close) = (
        if start > 0 {
            "… "
        } else {
            ""
        },
        if end < text.len() {
            " …"
        } else {
            ""
        },
    );
    format!("{open}{}{close}", kept.trim())
}

/// A chunk under construction.
struct Packed {
    units: Vec<ChunkUnit>,
    chars: usize,
    meta: Meta,
    bibliography: bool,
    /// A table or figure: never merged with another chunk.
    solo: bool,
    /// A piece of a split unit: never merged with another chunk.
    split: bool,
    /// The index in its section of the table or figure unit it is (a piece of).
    float: Option<usize>,
}

impl Packed {
    fn new(unit: ChunkUnit, kind: Kind, meta: &Meta, bibliography: bool) -> Self {
        Self {
            chars: unit_chars(&unit),
            units: vec![unit],
            meta: meta.clone(),
            bibliography,
            solo: kind.is_solo(),
            split: false,
            float: None,
        }
    }

    fn push(&mut self, unit: ChunkUnit, meta: &Meta) {
        self.chars += UNIT_SEPARATOR.chars().count() + unit_chars(&unit);
        self.units.push(unit);
        self.meta.absorb(meta);
    }
}

/// The characters of a unit's text.
fn unit_chars(unit: &ChunkUnit) -> usize {
    unit.parts.iter().map(|part| part.text.chars().count()).sum::<usize>()
        + unit.sep.chars().count() * unit.parts.len().saturating_sub(1)
}

/// Packs the units of one section: units grow a chunk up to `target_chars`; tables, figures and
/// units over `target_chars` stand alone, and units over `max_chars` are split first. A glued float
/// joins the chunk of the unit before it when both fit `max_chars`, else starts the next chunk.
fn pack(section: &Section, config: &ChunkingConfig) -> Vec<Packed> {
    let separator = UNIT_SEPARATOR.chars().count();
    let mut out: Vec<Packed> = Vec::new();
    let mut current: Option<Packed> = None;
    // Tables and figures are floats: they become chunks of their own, emitted after the text
    // chunk they interrupt, which stays open across them.
    let mut floats: Vec<Packed> = Vec::new();
    let units = units::join_proofs(section.units.clone(), config.max_chars);
    for (index, unit) in units.iter().enumerate() {
        let text = unit.whole();
        let chars = unit_chars(&text);
        let whole = |text: ChunkUnit| Packed::new(text, unit.kind, &unit.meta, unit.bibliography);
        let pieces = || {
            unit.pieces(config).into_iter().map(|piece| {
                let mut packed = Packed::new(piece, unit.kind, &unit.meta, unit.bibliography);
                packed.split = true;
                packed
            })
        };
        if unit.glued {
            let before = current.as_mut().or_else(|| out.last_mut().filter(|last| !last.solo && !last.split));
            if let Some(before) = before
                && before.chars + separator + chars <= config.max_chars
            {
                before.push(text, &unit.meta);
                continue;
            }
            out.extend(current.take());
            out.append(&mut floats);
            if chars > config.max_chars {
                out.extend(pieces());
            } else {
                out.push(whole(text));
            }
            continue;
        }
        if unit.kind.is_solo() {
            let float = |mut packed: Packed| {
                packed.float = Some(index);
                packed
            };
            if chars > config.max_chars {
                floats.extend(pieces().map(float));
            } else {
                floats.push(float(whole(text)));
            }
            if current.is_none() {
                out.append(&mut floats);
            }
            continue;
        }
        let fits = current.as_ref().is_some_and(|open| {
            open.bibliography == unit.bibliography && open.chars + separator + chars <= config.target_chars
        });
        if chars <= config.target_chars && fits {
            if let Some(open) = current.as_mut() {
                open.push(text, &unit.meta);
            }
            continue;
        }
        out.extend(current.take());
        out.append(&mut floats);
        if chars > config.max_chars {
            out.extend(pieces());
        } else if chars > config.target_chars {
            out.push(whole(text));
        } else {
            current = Some(whole(text));
        }
    }
    out.extend(current);
    merge_short_tail(&mut out, config);
    out.append(&mut floats);
    out
}

/// A section's last chunk shorter than `min_chars` joins the previous one when the result fits.
fn merge_short_tail(chunks: &mut Vec<Packed>, config: &ChunkingConfig) {
    let [.., previous, last] = chunks.as_slice() else {
        return;
    };
    let mergeable = !(previous.solo || last.solo || previous.split || last.split)
        && previous.bibliography == last.bibliography
        && last.chars < config.min_chars
        && previous.chars + UNIT_SEPARATOR.chars().count() + last.chars <= config.max_chars;
    if mergeable
        && let Some(last) = chunks.pop()
        && let Some(previous) = chunks.last_mut()
    {
        for unit in last.units {
            previous.push(unit, &last.meta);
        }
    }
}

/// Splits `text` into pieces of about `limit` characters at sentence boundaries (whitespace, then
/// the character limit, for a sentence that is itself too long). Every piece after the first
/// starts with the previous piece's last sentence, as overlap, when that stays within `max`.
pub(super) fn split_text(text: &str, limit: usize, max: usize) -> Vec<String> {
    let pieces = split_sentences(text, limit);
    let mut out: Vec<String> = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        let overlap = index
            .checked_sub(1)
            .and_then(|previous| pieces.get(previous))
            .map(|previous| sentences(previous))
            .filter(|previous| previous.len() > 1)
            .and_then(|previous| previous.last().map(|sentence| sentence.trim().to_owned()))
            .filter(|sentence| {
                sentence.chars().count() <= limit / 2 && sentence.chars().count() + 1 + piece.chars().count() <= max
            });
        out.push(match overlap {
            Some(sentence) => format!("{sentence} {piece}"),
            None => piece.clone(),
        });
    }
    out
}

fn split_sentences(text: &str, limit: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut current_len = 0;
    for sentence in sentences(text) {
        let mut remaining: &str = sentence;
        while remaining.chars().count() > limit {
            let (head, tail) = cut_at_whitespace(remaining, limit);
            if current_len > 0 {
                pieces.push(std::mem::take(&mut current));
                current_len = 0;
            }
            pieces.push(head.trim().to_owned());
            remaining = tail;
        }
        let length = remaining.chars().count();
        if current_len + length > limit && current_len > 0 {
            pieces.push(std::mem::take(&mut current));
            current_len = 0;
        }
        current.push_str(remaining);
        current_len += length;
    }
    pieces.push(current);
    pieces.into_iter().map(|piece| piece.trim().to_owned()).filter(|piece| !piece.is_empty()).collect()
}

/// Sentence slices (terminator and trailing whitespace included). A line break inside a
/// paragraph is only whitespace.
pub(crate) fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let end = index + ch.len_utf8();
        let terminator = matches!(ch, '.' | '!' | '?' | '\u{3002}' | '\u{ff01}' | '\u{ff1f}');
        if terminator && chars.peek().is_none_or(|(_, next)| next.is_whitespace()) {
            out.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Cuts `text` after at most `limit` characters, preferring the last whitespace.
fn cut_at_whitespace(text: &str, limit: usize) -> (&str, &str) {
    let mut cut = text.len();
    let mut last_space = None;
    for (count, (index, ch)) in text.char_indices().enumerate() {
        if count == limit {
            cut = index;
            break;
        }
        if ch.is_whitespace() {
            last_space = Some(index + ch.len_utf8());
        }
    }
    let cut = last_space.filter(|space| *space > 0).unwrap_or(cut);
    text.split_at(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::mineru::document::{self, Block, Note};
    use crate::semantic::mineru::references::RefKind;

    fn block(block_type: &str, content: &str) -> Block {
        Block {
            block_type: block_type.to_owned(),
            content: content.to_owned(),
            level: None,
            bbox: None,
            image_source: None,
            continues_prev: false,
            captions: Vec::new(),
            footnotes: Vec::new(),
        }
    }

    fn text(content: &str) -> Block {
        block("text", content)
    }

    fn heading(title: &str) -> Block {
        Block {
            level: Some(2),
            ..block("paragraph_title", title)
        }
    }

    fn note(content: &str) -> Note {
        Note {
            content: content.to_owned(),
            bbox: None,
        }
    }

    fn captioned(block_type: &str, content: &str, captions: &[&str], image: Option<&str>) -> Block {
        Block {
            captions: captions.iter().map(|caption| note(caption)).collect(),
            image_source: image.map(str::to_owned),
            ..block(block_type, content)
        }
    }

    fn page(page_idx: u32, blocks: Vec<Block>) -> crate::semantic::mineru::document::Page {
        crate::semantic::mineru::document::Page {
            page_idx,
            blocks,
        }
    }

    fn document(pages: Vec<crate::semantic::mineru::document::Page>) -> Document {
        Document {
            producer_version: None,
            pages,
        }
    }

    fn chunks_with(blocks: Vec<Block>, config: &ChunkingConfig) -> Vec<Chunk> {
        chunk_document(&document(vec![page(0, blocks)]), config)
    }

    fn chunks(blocks: Vec<Block>) -> Vec<Chunk> {
        chunks_with(blocks, &ChunkingConfig::default())
    }

    fn small(target_chars: usize, max_chars: usize) -> ChunkingConfig {
        ChunkingConfig {
            target_chars,
            max_chars,
            min_chars: 1,
            ..ChunkingConfig::default()
        }
    }

    fn texts(chunks: &[Chunk]) -> Vec<&str> {
        chunks.iter().map(|chunk| chunk.text.as_str()).collect()
    }

    fn fixture_chunks() -> Vec<Chunk> {
        let parsed = document::parse(include_bytes!("fixtures/structured_content.json")).expect("fixture");
        chunk_document(&parsed, &ChunkingConfig::default())
    }

    // --- structure ---

    #[test]
    fn headings_split_sections_and_build_the_path() {
        let chunks = chunks(vec![
            heading("2 Methods"),
            text("First paragraph."),
            text("Second paragraph."),
            heading("3 Results"),
            text("Result text."),
        ]);
        assert_eq!(texts(&chunks), ["First paragraph.\n\nSecond paragraph.", "Result text."]);
        assert_eq!(chunks[0].heading_path, vec!["2 Methods"]);
        assert_eq!(chunks[1].heading_path, vec!["3 Results"]);
        assert_eq!(chunks.iter().map(|chunk| chunk.ordinal).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn heading_depth_follows_numbering_not_the_reported_level() {
        let chunks = chunks(vec![
            heading("2 Methods"),
            text("Intro."),
            heading("2.1 Data"),
            text("Data."),
            heading("2.2 Model"),
            text("Model."),
            heading("3 Results"),
            text("Results."),
            heading("Chapter 4 Extras"),
            heading("4.1 More"),
            text("More."),
        ]);
        let paths: Vec<_> = chunks.iter().map(|chunk| chunk.heading_path.join(" > ")).collect();
        assert_eq!(
            paths,
            ["2 Methods", "2 Methods > 2.1 Data", "2 Methods > 2.2 Model", "3 Results", "Chapter 4 Extras > 4.1 More"]
        );
    }

    #[test]
    fn a_later_doc_title_resets_the_stack_and_is_not_in_any_path() {
        let title = Block {
            level: Some(1),
            ..block("doc_title", "**A Paper**")
        };
        let chunks = chunks(vec![heading("1 Intro"), text("A."), title, text("B.")]);
        let paths: Vec<_> = chunks.iter().map(|chunk| chunk.heading_path.clone()).collect();
        assert_eq!(paths, vec![vec!["1 Intro".to_owned()], Vec::new()]);
        assert_eq!(texts(&chunks), ["A.", "B."]);
        assert!(chunks.iter().all(|chunk| !chunk.front_matter), "the document does not open with its title");
    }

    #[test]
    fn front_matter_runs_from_the_title_to_the_first_heading_of_its_page_or_its_abstract() {
        let title = || block("doc_title", "**A Paper**");
        let front = |chunks: &[Chunk]| -> Vec<String> {
            chunks.iter().filter(|chunk| chunk.front_matter).map(|chunk| chunk.text.clone()).collect()
        };
        let with_abstract = chunks(vec![
            text("RESEARCH ARTICLE"),
            title(),
            text("Authors."),
            heading("OPEN ACCESS"),
            text("Citation."),
            heading("Abstract"),
            text("We study."),
            heading("1 Intro"),
            text("Body."),
        ]);
        assert_eq!(front(&with_abstract), ["RESEARCH ARTICLE\n\nA Paper\n\nAuthors.\n\nOPEN ACCESS\n\nCitation."]);
        assert!(with_abstract[0].heading_path.is_empty());
        let body: Vec<&[String]> = with_abstract[1..].iter().map(|chunk| chunk.heading_path.as_slice()).collect();
        assert_eq!(body, [&["Abstract".to_owned()][..], &["1 Intro".to_owned()][..]]);

        let first_heading = chunks(vec![title(), text("Authors."), heading("Notes"), text("Remark.")]);
        assert_eq!(front(&first_heading), ["A Paper\n\nAuthors."]);
        let title_page = chunk_document(
            &document(vec![
                page(0, vec![title(), text("Authors.")]),
                page(1, vec![text("Body text."), heading("2 More"), text("More.")]),
            ]),
            &ChunkingConfig::default(),
        );
        assert_eq!(front(&title_page), ["A Paper\n\nAuthors."], "never past the title's page");
        assert!(front(&chunks(vec![heading("Preface"), text("Words."), title(), text("Authors.")])).is_empty());
    }

    #[test]
    fn heading_markup_is_cleaned() {
        let chunks = chunks(vec![heading("**Bold Heading**"), text("x")]);
        assert_eq!(chunks[0].heading_path, vec!["Bold Heading"]);
    }

    #[test]
    fn unknown_types_are_text_and_furniture_only_documents_are_empty() {
        let unknown = chunks(vec![block("formula_group", "mystery")]);
        assert_eq!(unknown[0].block_types, vec!["formula_group"]);
        assert!(chunks(vec![heading("Only a heading"), text("  ")]).is_empty());
        assert!(chunks(vec![block("header", "Running"), block("page_number", "3")]).is_empty());
    }

    // --- element policy ---

    #[test]
    fn furniture_is_dropped_by_default_and_the_drop_list_is_configurable() {
        let blocks = vec![
            block("header", "6.5 BERNOULLI NUMBERS"),
            text("Body."),
            block("page_number", "287"),
            block("aside_text", "margin"),
            block("index", "Aardvark, 3"),
            block("page_footnote", "A footnote."),
        ];
        assert_eq!(texts(&chunks(blocks.clone())), ["Body.\n\nA footnote."]);
        let mut config = ChunkingConfig::default();
        config.drop.push("page_footnote".to_owned());
        assert_eq!(texts(&chunks_with(blocks.clone(), &config)), ["Body."]);
        config.drop.clear();
        let kept = chunks_with(blocks, &config);
        assert!(kept[0].text.contains("6.5 BERNOULLI NUMBERS") && kept[0].text.contains("287"));
    }

    #[test]
    fn footnotes_attach_to_the_most_recent_text_unit_of_their_page() {
        let first = "a".repeat(1000);
        let second = "B".repeat(1000);
        let attached = chunks(vec![text(&first), text(&second), block("page_footnote", "Note one.")]);
        assert_eq!(attached.len(), 2);
        assert_eq!(attached[1].text, format!("{second}\n\nNote one."));
        assert!(!attached[0].text.contains("Note one."));
        assert_eq!(texts(&chunks(vec![block("page_footnote", "Only a note.")])), ["Only a note."]);
    }

    #[test]
    fn a_paragraph_continued_on_the_next_page_is_joined() {
        let continued = Block {
            continues_prev: true,
            ..text("unbiased.")
        };
        let chunks = chunk_document(
            &document(vec![
                page(1, vec![text("Earlier."), text("Note that the estimator is")]),
                page(2, vec![continued, text("Another.")]),
            ]),
            &ChunkingConfig::default(),
        );
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "Earlier.\n\nNote that the estimator is unbiased.\n\nAnother.");
        assert_eq!(chunks[0].pages, vec![2, 3]);
        let orphan = Block {
            continues_prev: true,
            ..text("alone")
        };
        assert_eq!(texts(&self::chunks(vec![orphan])), ["alone"]);
    }

    #[test]
    fn an_unmarked_sentence_broken_by_a_float_or_a_page_is_joined() {
        let figure = captioned("image", "", &["Figure 6. Threads."], None);
        let chunks = chunk_document(
            &document(vec![
                page(1, vec![text("Earlier. The block and thread sizes")]),
                page(2, vec![figure, text("must be chosen first."), text("ends here."), text("Then a new one")]),
            ]),
            &ChunkingConfig::default(),
        );
        assert_eq!(
            texts(&chunks),
            [
                "Earlier. The block and thread sizes must be chosen first.\n\nends here.\n\nThen a new one",
                "Figure 6. Threads."
            ],
            "only a lowercase start after an unfinished sentence joins"
        );
    }

    #[test]
    fn bibliography_is_flagged_or_dropped() {
        for title in ["References", "7. References", "VII. REFERENCES", "Literature Cited", "  Références "] {
            let flagged = chunks(vec![heading(title), text("[1] A. Author.")]);
            assert!(flagged[0].bibliography, "{title}");
        }
        for title in ["Related Work", "Reference Frames", "Conclusions"] {
            assert!(!chunks(vec![heading(title), text("Body.")])[0].bibliography, "{title}");
        }
        let nested = chunks(vec![heading("7 References"), heading("7.1 Primary sources"), text("[1] Source.")]);
        assert!(!nested[0].bibliography, "the nearest heading decides");
        let by_block = chunks(vec![heading("Notes"), text("Prose."), block("ref_text", "[1] Cited work.")]);
        assert_eq!(by_block.iter().map(|chunk| chunk.bibliography).collect::<Vec<_>>(), [false, true]);

        let config = ChunkingConfig {
            bibliography: BibliographyPolicy::Drop,
            ..ChunkingConfig::default()
        };
        let dropped = chunks_with(
            vec![
                heading("Notes"),
                text("Prose."),
                block("ref_text", "[1] Cited."),
                heading("References"),
                text("[2] B."),
            ],
            &config,
        );
        assert_eq!(texts(&dropped), ["Prose."]);
    }

    // --- packing ---

    #[test]
    fn packs_units_up_to_the_target() {
        let paragraph = "a".repeat(700);
        let packed = chunks(vec![text(&paragraph); 5]);
        assert_eq!(packed.len(), 3, "2 + 2 + 1 paragraphs");
        assert!(packed.iter().all(|chunk| chunk.text.chars().count() <= 1600));
    }

    #[test]
    fn a_unit_between_target_and_max_is_its_own_chunk() {
        let long = "A".repeat(2000);
        let outro = "O".repeat(400);
        let packed = chunks(vec![text("intro"), text(&long), text(&outro)]);
        assert_eq!(texts(&packed), ["intro", long.as_str(), outro.as_str()]);
    }

    #[test]
    fn a_short_section_remainder_is_merged_when_it_fits() {
        let body = "a".repeat(1500);
        let merged = chunks(vec![text(&body), text(&"B".repeat(200))]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].text.chars().count(), 1702);
        let kept = chunks(vec![text(&body), text(&"B".repeat(400))]);
        assert_eq!(kept.len(), 2, "a remainder of at least min_chars stays");
        let across = chunks(vec![text(&body), heading("2 Next"), text("tiny")]);
        assert_eq!(across.len(), 2, "never across sections");
    }

    #[test]
    fn a_very_long_paragraph_is_split_at_sentences_with_overlap() {
        let sentence = "This sentence is exactly seventy characters long, give or take a few.";
        let packed = chunks(vec![text(&vec![sentence; 100].join(" "))]);
        assert!(packed.len() >= 4);
        for chunk in &packed {
            assert!(chunk.text.chars().count() <= 3200);
            assert!(chunk.text.starts_with("This sentence") && chunk.text.ends_with("few."), "whole sentences only");
        }
        for pair in packed.windows(2) {
            assert!(pair[1].text.starts_with(sentence), "the last sentence of the previous piece is repeated");
            assert!(pair[0].text.ends_with(sentence));
        }
    }

    #[test]
    fn a_line_break_inside_a_paragraph_is_not_a_sentence_boundary() {
        let wrapped = chunks(vec![text("We study the Monte\nCarlo procedure as follows"), block("equation", "x")]);
        assert_eq!(texts(&wrapped), ["We study the Monte\nCarlo procedure as follows\n\n$$x$$"]);
        let sentences_of = |text: &str| sentences(text).len();
        assert_eq!(sentences_of("One. Two\nstill two. Three."), 3);
    }

    #[test]
    fn text_without_sentence_boundaries_splits_at_whitespace_then_characters() {
        for chunk in chunks(vec![text(&"word ".repeat(1500))]) {
            assert!(chunk.text.chars().count() <= 3200);
            assert!(chunk.text.ends_with("word"), "cut at whitespace");
        }
        let solid = chunks(vec![text(&"x".repeat(7000))]);
        assert!(solid.iter().all(|chunk| chunk.text.chars().count() <= 3200));
        assert_eq!(solid.iter().map(|chunk| chunk.text.len()).sum::<usize>(), 7000);
    }

    // --- equations ---

    #[test]
    fn an_equation_stays_with_its_introduction_and_where_clause() {
        let blocks = vec![
            text("The estimator is defined as"),
            block("equation", "\\hat{\\theta} = \\bar{x}"),
            text("where n is the sample size."),
        ];
        let packed = chunks_with(blocks, &small(20, 400));
        assert_eq!(
            texts(&packed),
            ["The estimator is defined as\n\n$$\\hat{\\theta} = \\bar{x}$$\n\nwhere n is the sample size."]
        );
        assert_eq!(packed[0].block_types, vec!["text", "equation"]);
    }

    #[test]
    fn only_the_last_sentence_joins_when_the_introduction_ends_a_sentence() {
        let ends = vec![text("Earlier remarks come first. The estimator is given by."), block("equation", "x")];
        assert_eq!(
            texts(&chunks_with(ends, &small(40, 400))),
            ["Earlier remarks come first.", "The estimator is given by.\n\n$$x$$"]
        );
        let colon = vec![text("Earlier remarks come first. We now have:"), block("equation", "x")];
        assert_eq!(texts(&chunks_with(colon, &small(40, 400))), ["Earlier remarks come first. We now have:\n\n$$x$$"]);
    }

    #[test]
    fn continuation_needs_a_lowercase_start_or_a_defining_word() {
        let with = |after: &str| {
            let packed = chunks_with(vec![text("Let:"), block("equation", "x=1"), text(after)], &small(15, 400));
            packed.into_iter().map(|chunk| chunk.text).collect::<Vec<_>>()
        };
        assert_eq!(with("where y is"), ["Let:\n\n$$x=1$$\n\nwhere y is"]);
        assert_eq!(with("Where y is"), ["Let:\n\n$$x=1$$\n\nWhere y is"]);
        assert_eq!(with("Then we conclude."), ["Let:\n\n$$x=1$$", "Then we conclude."]);
    }

    #[test]
    fn consecutive_equations_join_one_group_and_equations_are_never_cut() {
        let long = "y + ".repeat(80).trim_end().to_owned();
        let packed =
            chunks_with(vec![text("Define:"), block("equation", "a = 1"), block("equation", &long)], &small(50, 100));
        assert!(packed.iter().any(|chunk| chunk.text.contains(&format!("$${long}$$"))));
        assert!(packed.iter().all(|chunk| chunk.text.matches("$$").count() % 2 == 0), "no equation is cut");
        let group = chunks(vec![text("Define:"), block("equation", "a = 1"), block("equation", "b = 2")]);
        assert_eq!(texts(&group), ["Define:\n\n$$a = 1$$\n\n$$b = 2$$"]);
    }

    #[test]
    fn an_image_only_equation_becomes_a_marker_and_keeps_its_image() {
        let image = Block {
            image_source: Some("images/eq1.png".to_owned()),
            bbox: Some([0.1, 0.2, 0.3, 0.4]),
            ..block("equation", "")
        };
        let packed = chunks(vec![text("Before it:"), image, block("equation", "")]);
        assert_eq!(texts(&packed), ["Before it:\n\n[equation]"]);
        assert_eq!(packed[0].images, vec!["images/eq1.png"]);
        assert_eq!(packed[0].boxes.len(), 1);
    }

    // --- statements, lists, code ---

    #[test]
    fn a_statement_runs_to_its_end_marker_and_a_proof_joins_it() {
        let blocks = vec![
            text("Theorem 2. Let X be bounded."),
            text("Then E[X] exists."),
            text("Proof. Immediate. \u{220e}"),
            text("Later text here."),
        ];
        assert_eq!(
            texts(&chunks_with(blocks, &small(60, 400))),
            ["Theorem 2. Let X be bounded.\n\nThen E[X] exists.\n\nProof. Immediate. \u{220e}", "Later text here."]
        );
    }

    #[test]
    fn a_statement_ends_at_the_next_statement_and_floats_do_not_interrupt_it() {
        let blocks = vec![
            text("Lemma 1. First."),
            text("Remark 2. Second."),
            block("table", "| a |\n| --- |\n| 1 |"),
            text("Tail of second."),
        ];
        let packed = chunks_with(blocks, &small(30, 400));
        let texts: Vec<&str> = packed.iter().map(|chunk| chunk.text.as_str()).collect();
        assert_eq!(texts, ["Lemma 1. First.", "Remark 2. Second.\n\nTail of second.", "| a |\n| --- |\n| 1 |"]);
    }

    #[test]
    fn a_figure_inside_a_paragraph_does_not_split_it() {
        let mut figure = block("image", "");
        figure.captions = vec![Note {
            content: "Figure 1. A plot.".to_owned(),
            bbox: None,
        }];
        let mut tail = text("using the filter:");
        tail.continues_prev = true;
        let blocks = vec![text("We combine the images"), figure, tail, block("equation", "x = y")];
        let packed = chunks(blocks);
        let texts: Vec<&str> = packed.iter().map(|chunk| chunk.text.as_str()).collect();
        assert_eq!(texts, ["We combine the images using the filter:\n\n$$x = y$$", "Figure 1. A plot."]);
    }

    #[test]
    fn a_proof_too_large_to_join_stays_separate() {
        let blocks =
            vec![text(&format!("Theorem 1. {}", "a".repeat(1500))), text(&format!("Proof. {}", "b".repeat(1800)))];
        let packed = chunks(blocks);
        assert_eq!(packed.len(), 2);
        assert!(!packed[0].text.contains("Proof."));
    }

    #[test]
    fn a_long_statement_is_split_at_paragraphs_with_the_label_repeated() {
        let blocks =
            vec![text(&format!("Theorem 2. {}", "a".repeat(1500))), text(&"B".repeat(1500)), text(&"C".repeat(1500))];
        let packed = chunks(blocks);
        assert_eq!(packed.len(), 3);
        assert!(packed[0].text.starts_with("Theorem 2. aaa"));
        assert!(packed[1].text.starts_with("Theorem 2.\n\nBBB"));
        assert!(packed[2].text.starts_with("Theorem 2.\n\nCCC"));
    }

    #[test]
    fn a_long_list_is_split_between_items_only() {
        let items: Vec<String> = (0..40).map(|i| format!("- item {i} {}", "x".repeat(90))).collect();
        let packed = chunks(vec![block("list", &items.join("\n"))]);
        assert!(packed.len() > 1);
        let lines: Vec<&str> = packed.iter().flat_map(|chunk| chunk.text.lines()).collect();
        assert_eq!(lines, items.iter().map(String::as_str).collect::<Vec<_>>(), "items intact and in order");
        assert!(packed.iter().all(|chunk| chunk.text.chars().count() <= 1600));
    }

    #[test]
    fn code_is_one_unit_with_its_caption() {
        let code = captioned("code", "fn main() {\n    run();\n}", &["Listing 1"], None);
        let packed = chunks(vec![text("Before."), code]);
        assert_eq!(texts(&packed), ["Before.\n\nListing 1\nfn main() {\n    run();\n}"]);
    }

    // --- tables and figures ---

    #[test]
    fn html_tables_become_markdown_with_their_caption_and_float_out_of_the_text() {
        let html = "<table><tr><td rowspan=\"2\">Method</td><td colspan=\"2\">Mean</td></tr><tr><td>a</td><td>b</td></tr></table>";
        let table = captioned("table", html, &["Table 1. Results"], None);
        let packed = chunks(vec![text("Before."), table, text("After.")]);
        assert_eq!(
            texts(&packed),
            ["Before.\n\nAfter.", "Table 1. Results\n| Method | a | b |\n| --- | --- | --- |\n|  | Mean |  |"]
        );
    }

    #[test]
    fn an_oversized_table_is_split_by_rows_repeating_caption_and_header() {
        let rows: Vec<String> = (0..300).map(|i| format!("| row {i} | value {i} |")).collect();
        let content = format!("| key | value |\n| --- | --- |\n{}", rows.join("\n"));
        let packed = chunks(vec![captioned("table", &content, &["Table 2. Big"], None)]);
        assert!(packed.len() > 1);
        for chunk in &packed {
            assert!(chunk.text.starts_with("Table 2. Big\n| key | value |\n| --- | --- |\n| row "));
            assert!(chunk.text.chars().count() <= 3200);
        }
        let body: usize = packed.iter().map(|chunk| chunk.text.lines().count() - 3).sum();
        assert_eq!(body, 300, "every row appears once");
    }

    #[test]
    fn figure_captions_form_a_chunk_with_the_image_and_consecutive_figures_merge() {
        let panel_a = captioned("chart", "", &["(a) left"], Some("images/a.jpg"));
        let panel_b = captioned("chart", "", &["(b) right", "Figure 1. Coverage."], Some("images/b.jpg"));
        let packed = chunks(vec![text("Before."), panel_a, panel_b, text("After.")]);
        // The figure is a float: its chunk follows the text it interrupts, which stays whole.
        assert_eq!(texts(&packed), ["Before.\n\nAfter.", "(a) left\n(b) right\nFigure 1. Coverage."]);
        assert_eq!(packed[1].images, vec!["images/a.jpg", "images/b.jpg"]);
        assert_eq!(packed[1].block_types, vec!["chart"]);
    }

    #[test]
    fn a_figure_without_captions_only_attaches_its_image() {
        let bare = Block {
            image_source: Some("images/x.png".to_owned()),
            ..block("image", "")
        };
        let inline = Block {
            image_source: Some("data:image/png;base64,AAAA".to_owned()),
            ..block("image", "")
        };
        let packed = chunks(vec![bare.clone(), text("Body."), bare, inline]);
        assert_eq!(texts(&packed), ["Body."]);
        assert_eq!(packed[0].images, vec!["images/x.png"], "data URIs are not image entries");
        assert_eq!(packed[0].block_types, vec!["text", "image"]);
    }

    // --- references ---

    #[test]
    fn references_resolve_labels_defined_elsewhere_in_the_document() {
        let tagged = Block {
            bbox: Some([0.1, 0.1, 0.9, 0.2]),
            ..block("equation", "x = y \\tag{3}")
        };
        let packed = chunk_document(
            &document(vec![
                page(1, vec![heading("1 Setup"), text("Define the model:"), tagged]),
                page(
                    4,
                    vec![
                        heading("2 Use"),
                        text("Substituting Eq. (3) gives the bound, see Figure 9 and Table 1."),
                        captioned("table", "| a |", &["Table 1. Numbers"], None),
                    ],
                ),
            ]),
            &ChunkingConfig::default(),
        );
        assert!(packed[0].references.is_empty(), "an object inside the chunk is skipped");
        let references = &packed[1].references;
        assert_eq!(references.len(), 1, "unknown Figure 9 is not recorded, Table 1 now stands in the chunk");
        assert_eq!(
            (references[0].kind, references[0].label.as_str(), references[0].page, references[0].text.as_str()),
            (RefKind::Equation, "3", 2, "x = y \\tag{3}")
        );
    }

    // --- pages, boxes, markdown ---

    #[test]
    fn pages_and_boxes_are_one_based_sorted_and_unique() {
        let mut first = text("a");
        first.bbox = Some([0.1, 0.1, 0.9, 0.2]);
        let mut second = text("b");
        second.bbox = Some([0.1, 0.3, 0.9, 0.4]);
        let packed = chunk_document(
            &document(vec![page(4, vec![first.clone(), first]), page(5, vec![second])]),
            &ChunkingConfig::default(),
        );
        assert_eq!(packed[0].pages, vec![5, 6]);
        assert_eq!(packed[0].boxes.len(), 2);
        assert_eq!((packed[0].boxes[0].page, packed[0].boxes[1].page), (5, 6));
    }

    // --- fixtures and snapshots ---

    #[test]
    fn chunking_is_deterministic_and_the_fixture_round_trips_through_the_cache() {
        assert_eq!(fixture_chunks(), fixture_chunks());
        assert!(fixture_chunks().iter().any(|chunk| chunk.block_types.iter().any(|t| t == "pull_quote")));
        let fixture: &[u8] = include_bytes!("fixtures/structured_content.json");
        let zip = crate::semantic::cache::test_zip(&[
            ("markdown.md", b"# A Study of Things"),
            ("structured_content.json", fixture),
            ("images/page_2_image_0.jpg", b"jpg"),
        ]);
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = crate::semantic::cache::MineruCache::new(temporary.path());
        let key = crate::semantic::cache::CacheKey::derive("ATT12345", Some("abc"), Some("standard"), "auto");
        cache.publish(&key, &zip).expect("publishes");
        assert!(cache.contains(&key).expect("hit"));
        let structured = crate::semantic::cache::read_structured_content(std::io::Cursor::new(&zip)).expect("reads");
        assert_eq!(
            chunk_document(&document::parse(&structured).expect("parses"), &ChunkingConfig::default()),
            fixture_chunks()
        );
    }

    fn summary(chunks: &[Chunk], text_chars: usize) -> String {
        let summary: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                serde_json::json!({
                    "ordinal": chunk.ordinal,
                    "heading_path": chunk.heading_path,
                    "pages": chunk.pages,
                    "block_types": chunk.block_types,
                    "images": chunk.images,
                    "boxes": chunk.boxes.len(),
                    "chars": chunk.text.chars().count(),
                    "bibliography": chunk.bibliography,
                    "references": chunk.references,
                    "text": chunk.text.chars().take(text_chars).collect::<String>(),
                    "elements": chunk.elements.iter().map(|element| serde_json::json!({
                        "ordinal": element.ordinal,
                        "kind": element.kind,
                        "labels": element.labels,
                        "page": element.page,
                        "image": element.image,
                        "content": element.content.chars().take(text_chars).collect::<String>(),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::to_string_pretty(&summary).expect("serializes")
    }

    #[test]
    fn fixture_chunks_match_reviewed_snapshot() {
        insta::assert_snapshot!("fixture-chunks", summary(&fixture_chunks(), 80));
    }

    #[test]
    fn synthetic_math_document_matches_reviewed_snapshot() {
        let title = Block {
            level: Some(1),
            ..block("doc_title", "On Estimators")
        };
        let continued = Block {
            continues_prev: true,
            ..text("estimator is unbiased for every n.")
        };
        let synthetic = document(vec![
            page(
                0,
                vec![
                    block("header", "Journal of Examples"),
                    title,
                    text("A. Author. Institute of Examples."),
                    heading("1. Introduction"),
                    text("We study the sample mean. It is defined as"),
                    block("equation", "\\bar{x} = \\frac{1}{n} \\sum_{i=1}^{n} x_i \\tag{1}"),
                    text("where n is the sample size and x_i are observations."),
                    text("Our main result is Theorem 1.1."),
                    block("page_number", "1"),
                ],
            ),
            page(
                1,
                vec![
                    heading("2. Results"),
                    heading("2.1. Unbiasedness"),
                    text("Theorem 1.1. For all n, the sample mean is unbiased."),
                    text("Proof. By linearity and Eq. (1), the"),
                    block("page_footnote", "Linearity of expectation is assumed."),
                ],
            ),
            page(
                2,
                vec![
                    continued,
                    text("Hence the claim follows. \u{220e}"),
                    captioned(
                        "chart",
                        "",
                        &["(a) Bias", "Figure 1. Bias of the sample mean."],
                        Some("images/page_2_chart_0.jpg"),
                    ),
                    captioned(
                        "table",
                        "<table><tr><td rowspan=\"2\">n</td><td colspan=\"2\">Error</td></tr><tr><td>mean</td><td>sd</td></tr><tr><td>10</td><td>0.1</td><td>0.2</td></tr></table>",
                        &["Table 1. Simulation error."],
                        None,
                    ),
                    text("As Figure 1 and Table 1 show, the error shrinks; see also Eq. (1)."),
                    heading("References"),
                    block("ref_text", "[1] A. Author, On means, 2020."),
                ],
            ),
        ]);
        insta::assert_snapshot!(
            "synthetic-math-document",
            summary(&chunk_document(&synthetic, &ChunkingConfig::default()), 400)
        );
    }

    // --- elements ---

    #[test]
    fn display_equations_figures_and_tables_become_elements_of_their_chunk() {
        let chunks = chunk_document(
            &document(vec![
                page(0, vec![heading("1 Intro"), text("Intro text.")]),
                page(
                    1,
                    vec![
                        heading("2 Model"),
                        text("The loss is defined as"),
                        block("equation", "L = \\sum_i (y_i - f(x_i))^2 \\tag{3}"),
                        text("where f is the model."),
                        block("equation", ""),
                        captioned("table", "<table><tr><td>a</td><td>b</td></tr></table>", &["Table 2. Errors."], None),
                    ],
                ),
            ]),
            &ChunkingConfig::default(),
        );
        let elements: Vec<&Element> = chunks.iter().flat_map(|chunk| &chunk.elements).collect();
        assert_eq!(elements.len(), 2, "an equation without LaTeX is no element: {elements:?}");
        let equation = elements[0];
        assert_eq!(
            (equation.kind, equation.labels.as_slice(), equation.page),
            (RefKind::Equation, &["3".to_owned()][..], 2)
        );
        assert_eq!(equation.content, "L = \\sum_i (y_i - f(x_i))^2 \\tag{3}");
        assert_eq!(equation.preceding, "The loss is defined as", "the sentence that introduces it");
        let holder = &chunks[equation.chunk_ordinal];
        assert!(holder.text.contains("$$L = ") && holder.elements.contains(equation), "the chunk holds it");
        let table = elements[1];
        assert_eq!((table.kind, table.labels.as_slice(), table.ordinal), (RefKind::Table, &["2".to_owned()][..], 1));
        assert_eq!(table.preceding, "where f is the model.", "the block before it, though its chunk starts with it");
        assert!(table.content.starts_with("Table 2. Errors.\n") && table.content.contains("| a | b |"));
        assert_eq!(chunks[table.chunk_ordinal].text, table.content, "a table chunk is its element");
    }

    #[test]
    fn panels_join_the_labelled_figure_and_captionless_images_are_no_elements() {
        let image = |captions: &[&str], source: &str| captioned("image", "", captions, Some(source));
        let chunks = chunks(vec![
            text("Body."),
            image(&[], "images/panel.jpg"),
            image(&["(a)"], "images/a.jpg"),
            image(&["(b)"], "images/b.jpg"),
            image(&["Figure 4. Both panels."], "images/whole.jpg"),
            image(&["Figure 5. Another figure."], "images/five.jpg"),
        ]);
        let figures: Vec<(Vec<String>, &str, Option<&str>)> = chunks
            .iter()
            .flat_map(|chunk| &chunk.elements)
            .map(|figure| (figure.labels.clone(), figure.content.as_str(), figure.image.as_deref()))
            .collect();
        assert_eq!(
            figures,
            [
                (vec!["4".to_owned()], "(a)\n(b)\nFigure 4. Both panels.", Some("images/whole.jpg")),
                (vec!["5".to_owned()], "Figure 5. Another figure.", Some("images/five.jpg")),
            ]
        );
    }

    #[test]
    fn consecutive_display_equations_are_one_run_with_their_labels() {
        let chunks = chunks(vec![
            text("We minimise the error. The system reads"),
            block("equation", "a = b \\tag{1}"),
            block("equation", "c = d \\tag{2}"),
            text("where a is given, and"),
            block("equation", "e = f \\tag{3}"),
        ]);
        let runs: Vec<(&str, Vec<String>, &str)> = chunks
            .iter()
            .flat_map(|chunk| &chunk.elements)
            .map(|run| (run.content.as_str(), run.labels.clone(), run.preceding.as_str()))
            .collect();
        assert_eq!(
            runs,
            [
                ("a = b \\tag{1}\nc = d \\tag{2}", vec!["1".to_owned(), "2".to_owned()], "The system reads"),
                ("e = f \\tag{3}", vec!["3".to_owned()], "where a is given, and"),
            ],
            "text between equations ends a run"
        );
    }

    #[test]
    fn the_last_sentence_after_an_equation_group_introduces_the_next_equation() {
        let blocks = |after: &str| {
            vec![text("The model reads:"), block("equation", "a = b"), text(after), block("equation", "c = d")]
        };
        let split = chunks_with(blocks("where a is the size. Transforming it gives:"), &small(40, 400));
        assert_eq!(
            texts(&split),
            ["The model reads:\n\n$$a = b$$\n\nwhere a is the size.", "Transforming it gives:\n\n$$c = d$$"]
        );
        assert_eq!(split[1].elements[0].preceding, "Transforming it gives:");
        let one = chunks_with(blocks("where a is the size, and"), &small(40, 400));
        assert_eq!(texts(&one), ["The model reads:\n\n$$a = b$$\n\nwhere a is the size, and\n\n$$c = d$$"]);
    }

    #[test]
    fn an_equation_number_in_its_own_text_block_tags_the_equation_before_it() {
        let chunks = chunks(vec![
            text("The shifted spectra read"),
            block("equation", "a = b"),
            block("page_number", "10"),
            text("(13a)"),
            block("equation", "c = d \\tag{13b}"),
            text("(7)"),
            text("Later, Eq. (13a) is used."),
        ]);
        let runs: Vec<(&str, Vec<String>)> = chunks
            .iter()
            .flat_map(|chunk| &chunk.elements)
            .map(|run| (run.content.as_str(), run.labels.clone()))
            .collect();
        assert_eq!(runs, [("a = b \\tag{13a}\nc = d \\tag{13b}", vec!["13a".to_owned(), "13b".to_owned()])]);
        assert!(chunks[0].text.contains("$$a = b \\tag{13a}$$\n\n$$c = d"), "{}", chunks[0].text);
        assert!(chunks[0].text.contains("(7)"), "a number after a tagged equation stays text");
    }

    #[test]
    fn text_drawn_inside_a_figure_is_left_out() {
        let at = |block: Block, bbox: [f64; 4]| Block {
            bbox: Some(bbox),
            ..block
        };
        let figure = at(captioned("chart", "", &["Figure 2. Error."], Some("images/f.jpg")), [0.1, 0.1, 0.9, 0.6]);
        let chunks = chunks(vec![
            at(text("Before the figure."), [0.1, 0.02, 0.9, 0.09]),
            figure,
            at(text("(a)"), [0.2, 0.09, 0.25, 0.12]),
            at(block("equation", "x = 1"), [0.4, 0.3, 0.5, 0.35]),
            at(text("Below it."), [0.1, 0.55, 0.9, 0.7]),
        ]);
        assert_eq!(texts(&chunks), ["Before the figure.\n\nBelow it.", "Figure 2. Error."]);
        assert_eq!(chunks.iter().map(|chunk| chunk.elements.len()).sum::<usize>(), 1, "no equation element");
    }

    #[test]
    fn an_element_is_located_in_its_chunk_text() {
        let chunks = chunks(vec![
            text("The system reads"),
            block("equation", "a = b"),
            block("equation", "c = d"),
            text("where a is given."),
            captioned("image", "", &["Figure 1. Plot.", "Source: us."], None),
        ]);
        let located: Vec<&str> = chunks
            .iter()
            .flat_map(|chunk| chunk.elements.iter().map(move |element| (chunk, element)))
            .filter_map(|(chunk, element)| element_range(&chunk.text, element).map(|range| &chunk.text[range]))
            .collect();
        assert_eq!(located, ["$$a = b$$\n\n$$c = d$$", "Figure 1. Plot.\nSource: us."]);
    }

    #[test]
    fn elements_keep_their_preceding_text_at_any_chunk_size() {
        let fixtures: [&[u8]; 2] = [
            include_bytes!("fixtures/standard_structured_content_full.json"),
            include_bytes!("fixtures/event_collapse_structured_content.json"),
        ];
        for structured in fixtures {
            let parsed = crate::semantic::mineru::document::parse(structured).expect("parses");
            let preceding = |target_chars, max_chars| {
                let config = ChunkingConfig {
                    target_chars,
                    max_chars,
                    ..ChunkingConfig::default()
                };
                chunk_paper(&parsed, &config)
                    .chunks
                    .iter()
                    .flat_map(|chunk| chunk.elements.iter().map(|element| (element.block, element.preceding.clone())))
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let small = preceding(1600, 3200);
            assert!(small.iter().filter(|(_, text)| !text.is_empty()).count() > 10, "the fixture has elements");
            assert_eq!(small, preceding(2400, 4800));
            assert_eq!(small, preceding(800, 1600));
        }
    }

    #[test]
    fn the_preceding_text_starts_at_a_sentence_and_keeps_at_most_300_characters() {
        let long = "word ".repeat(100);
        let kept = preceding_text(&format!("First sentence. {long}ends here\n\n"));
        assert!(kept.ends_with("ends here") && kept.chars().count() <= PRECEDING_CHARS, "{kept}");
        assert!(kept.starts_with("word "), "starts at a word: {kept}");
        assert_eq!(preceding_text("Done. Then\n\n"), "Then", "the last paragraph's last sentence");
        assert_eq!(preceding_text(""), "", "at the start of the section");
    }

    #[test]
    fn bibliography_chunks_hold_no_elements() {
        let chunks = chunks(vec![
            heading("References"),
            captioned("table", "<table><tr><td>a</td></tr></table>", &["Table 9. Cited."], None),
        ]);
        assert!(chunks.iter().all(|chunk| chunk.bibliography && chunk.elements.is_empty()), "{chunks:?}");
    }

    #[test]
    fn a_split_table_is_one_element_of_its_first_piece() {
        let rows: String = (0..40).map(|row| format!("<tr><td>row {row}</td><td>{row}</td></tr>")).collect();
        let chunks = chunks_with(
            vec![captioned("table", &format!("<table>{rows}</table>"), &["Table 1. Long."], None)],
            &small(200, 300),
        );
        assert!(chunks.len() > 1, "the table is split");
        assert_eq!(chunks.iter().map(|chunk| chunk.elements.len()).collect::<Vec<_>>()[0], 1);
        assert!(chunks[1..].iter().all(|chunk| chunk.elements.is_empty()));
        assert!(chunks[0].elements[0].content.contains("row 39"), "the element is the whole table");
    }

    // --- mentions ---

    #[test]
    fn a_float_mentioned_in_one_paragraph_joins_its_chunk() {
        let table = captioned("table", "<table><tr><td>a</td></tr></table>", &["Table 1. Numbers."], None);
        let figure = captioned("image", "", &["Figure 2. A plot."], Some("images/f.jpg"));
        let later = "Later text. ".repeat(150);
        let chunks = chunk_document(
            &document(vec![
                page(0, vec![heading("2 Method"), text("We measure. Figure 2 shows the setup."), table, figure]),
                page(
                    1,
                    vec![
                        heading("3 Results"),
                        text("Table 1 lists the numbers."),
                        text(&later),
                        text("As Figure 2 shows, it works."),
                    ],
                ),
            ]),
            &ChunkingConfig::default(),
        );
        let at = |start: &str| chunks.iter().position(|chunk| chunk.text.starts_with(start)).expect(start);
        let holder = at("Table 1 lists");
        assert!(
            chunks[holder].text.starts_with("Table 1 lists the numbers.\n\nTable 1. Numbers."),
            "the table follows its paragraph in its chunk: {}",
            chunks[holder].text
        );
        assert_eq!(chunks[holder].heading_path, ["3 Results"]);
        let placed = &chunks[holder].elements;
        assert_eq!((placed.len(), placed[0].kind, placed[0].chunk_ordinal), (1, RefKind::Table, holder));
        let figure = at("Figure 2. A plot.");
        assert_eq!(chunks[figure].elements.len(), 1, "mentioned in two chunks, the figure stays");
        assert_eq!(chunks[figure].heading_path, ["2 Method"]);
        let ordinals: Vec<usize> = chunks.iter().map(|chunk| chunk.ordinal).collect();
        assert_eq!(ordinals, (0..chunks.len()).collect::<Vec<_>>());
        let elements: Vec<usize> = chunks.iter().flat_map(|chunk| &chunk.elements).map(|e| e.ordinal).collect();
        assert_eq!(elements, [0, 1], "element ordinals follow the new order");
    }

    #[test]
    fn a_mentioned_float_too_large_to_join_its_paragraph_starts_the_next_chunk() {
        let rows: String = (0..60).map(|row| format!("<tr><td>{row}</td><td>value</td></tr>")).collect();
        let table = captioned("table", &format!("<table>{rows}</table>"), &["Table 1. Numbers."], None);
        let config = ChunkingConfig {
            target_chars: 400,
            max_chars: 800,
            min_chars: 0,
            ..ChunkingConfig::default()
        };
        let mentioning = format!("{} Table 1 lists the numbers.", "Earlier text. ".repeat(30));
        let chunks = chunk_document(
            &document(vec![page(0, vec![heading("3 Results"), table, text(&mentioning), text("After.")])]),
            &config,
        );
        let holder = chunks.iter().position(|chunk| chunk.text.ends_with("Table 1 lists the numbers.")).expect("text");
        let next = &chunks[holder + 1];
        assert!(next.text.starts_with("Table 1. Numbers."), "the table follows its paragraph: {}", next.text);
        assert_eq!(next.elements[0].kind, RefKind::Table);
    }

    #[test]
    fn mentions_are_the_mentioning_sentence_and_the_next_from_prose_only() {
        let chunks = chunks(vec![
            text("Intro. Table 1 lists the errors. They shrink with n. Unrelated."),
            captioned("table", "| a |", &["Table 1. Errors."], None),
            captioned("table", "| b |", &["Table 2. Same notation as Table 1."], None),
            text("The model reads"),
            block("equation", "a = b \\tag{1}"),
            heading("3 Later"),
            text("By Eq. (1) we conclude. See Table 1 again."),
        ]);
        let element = |kind: RefKind, label: &str| {
            let mut elements = chunks.iter().flat_map(|chunk| &chunk.elements);
            elements.find(|e| e.kind == kind && e.labels == [label]).expect(label).clone()
        };
        let table = element(RefKind::Table, "1");
        assert_eq!(table.mentions, ["Table 1 lists the errors. They shrink with n.", "See Table 1 again."]);
        assert!(element(RefKind::Table, "2").mentions.is_empty(), "a caption's mention does not count");
        let equation = element(RefKind::Equation, "1");
        assert_eq!(equation.mentions, ["By Eq. (1) we conclude. See Table 1 again."]);
        assert!(chunks[equation.chunk_ordinal].text.contains("$$a = b"), "an equation stays where it stands");
        assert!(chunks[table.chunk_ordinal].text.starts_with("Table 1. Errors."), "mentioned in two chunks, it stays");
    }

    #[test]
    fn mentions_are_capped_and_long_sentences_cut_around_the_mention() {
        let long = format!("{} Table 1 is here {}.", "word ".repeat(100), "more ".repeat(100));
        let mut blocks: Vec<Block> = (0..5).map(|n| text(&format!("Table 1 again, case {n}."))).collect();
        blocks.push(text(&long));
        blocks.push(captioned("table", "| a |", &["Table 1. Errors."], None));
        let chunks = chunks_with(blocks.clone(), &small(40, 4000));
        let table = chunks.iter().flat_map(|chunk| &chunk.elements).next().expect("table");
        assert_eq!(table.mentions.len(), MENTIONS);
        blocks.drain(..5);
        let chunks = chunks_with(blocks, &small(40, 4000));
        let mention = &chunks.iter().flat_map(|chunk| &chunk.elements).next().expect("table").mentions[0];
        assert!(mention.contains("Table 1 is here") && mention.starts_with("… word") && mention.ends_with("more …"));
        assert!(mention.chars().count() <= MENTION_CHARS + 4, "{mention}");
    }

    /// Every block type a chunk's parts carry.
    fn part_types(chunks: &[Chunk]) -> Vec<String> {
        let mut types: Vec<String> = chunks
            .iter()
            .flat_map(|chunk| chunk.units.iter().flat_map(|unit| unit.parts.iter().map(|part| part.block_type.clone())))
            .collect();
        types.sort();
        types.dedup();
        types
    }

    #[test]
    fn typed_units_rebuild_the_chunk_text() {
        let small_chunks = chunk_document(
            &document::parse(include_bytes!("fixtures/structured_content.json")).expect("fixture"),
            &small(400, 600),
        );
        for chunks in [fixture_chunks(), small_chunks] {
            let all = part_types(&chunks);
            for chunk in &chunks {
                assert_eq!(chunk.selected_text(Some(&all)).as_deref(), Some(chunk.text.as_str()), "{chunk:?}");
                assert_eq!(chunk.selected_text(None).as_deref(), Some(chunk.text.as_str()));
            }
        }
    }

    #[test]
    fn selected_text_keeps_only_the_chosen_block_types() {
        let chunks = chunks(vec![
            text("We study the sample mean. It is defined as"),
            block("equation", "\\bar{x} = \\frac{1}{n} \\sum x_i"),
            text("where n is the sample size."),
            captioned(
                "table",
                "<table><tr><td>n</td><td>err</td></tr><tr><td>10</td><td>0.1</td></tr></table>",
                &["Table 1. Error."],
                None,
            ),
        ]);
        let equations = ["equation".to_owned()];
        let tables = ["table".to_owned()];
        let texts = ["text".to_owned()];
        let selected: Vec<Option<String>> = chunks.iter().map(|chunk| chunk.selected_text(Some(&equations))).collect();
        assert_eq!(selected[0].as_deref(), Some("$$\\bar{x} = \\frac{1}{n} \\sum x_i$$"), "{chunks:?}");
        assert!(selected[1..].iter().all(Option::is_none), "the table chunk has no equation: {selected:?}");
        let table = chunks[1].selected_text(Some(&tables)).expect("table");
        assert!(table.starts_with("Table 1. Error.") && table.contains("| 10 |"), "{table}");
        let prose = chunks[0].selected_text(Some(&texts)).expect("text");
        assert_eq!(prose, "We study the sample mean. It is defined as\n\nwhere n is the sample size.");
        assert!(chunks[1].selected_text(Some(&texts)).is_none());
    }
}
