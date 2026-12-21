//! First chunking pass: MinerU blocks to atomic units, grouped by section.
//!
//! A unit is the smallest thing the packer may place into a chunk: a paragraph, an equation with
//! the text that introduces and defines it, a theorem-like statement, a list, a table, a figure's
//! captions or a piece of code. The element policy (what is dropped, joined or reattached) lives
//! here; packing and splitting by size live in [`super::chunker`].

use lazy_regex::{Lazy, Regex, lazy_regex};

use super::chunker::{
    BibliographyPolicy, ChunkBox, ChunkPart, ChunkUnit, ChunkingConfig, Element, sentences, split_text,
};
use super::document::{Block, Document, Note, Page};
use super::references::{Defined, RefKind, defined_by};
use super::table;

/// Separates units in a chunk and, by default, the parts of a unit.
pub(crate) const UNIT_SEPARATOR: &str = "\n\n";
const LINE_SEPARATOR: &str = "\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    /// Equation(s) with their introducing text and continuation.
    Equation,
    /// A theorem-like statement or proof with its following blocks.
    Statement,
    List,
    Table,
    Figure,
    Code,
}

impl Kind {
    /// Tables and figures never share a chunk with other units.
    pub(super) const fn is_solo(self) -> bool {
        matches!(self, Self::Table | Self::Figure)
    }
}

#[derive(Debug, Clone)]
struct Part {
    text: String,
    /// An equation: never cut inside.
    math: bool,
    /// The MinerU block type the text comes from.
    block_type: String,
}

impl Part {
    fn text(text: impl Into<String>, block_type: &str) -> Self {
        Self {
            text: text.into(),
            math: false,
            block_type: block_type.to_owned(),
        }
    }

    fn math(text: impl Into<String>, block_type: &str) -> Self {
        Self {
            text: text.into(),
            math: true,
            block_type: block_type.to_owned(),
        }
    }

    fn chunk_part(&self) -> ChunkPart {
        ChunkPart {
            block_type: self.block_type.clone(),
            text: self.text.clone(),
        }
    }
}

/// Where a unit comes from and what it carries.
#[derive(Debug, Clone, Default)]
pub(super) struct Meta {
    /// 1-based, sorted, unique.
    pub(super) pages: Vec<u32>,
    pub(super) block_types: Vec<String>,
    pub(super) boxes: Vec<ChunkBox>,
    /// `image_source` entries that are ZIP paths (data URIs excluded).
    pub(super) images: Vec<String>,
    /// Labelled objects (equation tags, figure and table captions) the unit contains.
    pub(super) defines: Vec<Defined>,
    /// Display equations, figures and tables the unit contains; ordinals are set per chunk.
    pub(super) elements: Vec<Element>,
}

impl Meta {
    fn of(page: u32, block: &Block) -> Self {
        let boxes = block
            .bbox
            .into_iter()
            .chain(block.captions.iter().chain(&block.footnotes).filter_map(|note| note.bbox))
            .map(|bbox| ChunkBox {
                page,
                bbox,
            })
            .collect();
        let images: Vec<String> = block
            .image_source
            .as_deref()
            .filter(|source| !source.is_empty() && !source.starts_with("data:"))
            .map(str::to_owned)
            .into_iter()
            .collect();
        let defines: Vec<Defined> = defined_by(block).into_iter().map(|(defined, _)| defined).collect();
        Self {
            pages: vec![page],
            block_types: vec![block.block_type.clone()],
            boxes,
            elements: element(page, block, defines.first().map(|(_, label)| label.clone()), images.first())
                .into_iter()
                .collect(),
            images,
            defines,
        }
    }

    pub(super) fn absorb(&mut self, other: &Self) {
        for page in &other.pages {
            if let Err(position) = self.pages.binary_search(page) {
                self.pages.insert(position, *page);
            }
        }
        for block_type in &other.block_types {
            if !self.block_types.contains(block_type) {
                self.block_types.push(block_type.clone());
            }
        }
        for chunk_box in &other.boxes {
            if !self.boxes.contains(chunk_box) {
                self.boxes.push(chunk_box.clone());
            }
        }
        for image in &other.images {
            if !self.images.contains(image) {
                self.images.push(image.clone());
            }
        }
        for defined in &other.defines {
            if !self.defines.contains(defined) {
                self.defines.push(defined.clone());
            }
        }
        for element in &other.elements {
            if !self.elements.contains(element) {
                self.elements.push(element.clone());
            }
        }
    }
}

/// The element a block is: a display equation with LaTeX, or a figure (`image`, `chart`) or table
/// with text. Blocks without text make no element (a captionless panel, an image-only equation).
fn element(page: u32, block: &Block, label: Option<String>, image: Option<&String>) -> Option<Element> {
    let notes = || note_lines(&block.captions).into_iter().chain(note_lines(&block.footnotes));
    let (kind, content) = match block.block_type.as_str() {
        "equation" => (RefKind::Equation, block.content.trim().to_owned()),
        "image" | "chart" => (RefKind::Figure, notes().collect::<Vec<_>>().join(LINE_SEPARATOR)),
        "table" => {
            let markdown = table::to_markdown(&block.content);
            let captions = note_lines(&block.captions).into_iter();
            let lines = captions.chain(markdown.lines().map(str::to_owned)).chain(note_lines(&block.footnotes));
            (RefKind::Table, lines.filter(|line| !line.trim().is_empty()).collect::<Vec<_>>().join(LINE_SEPARATOR))
        }
        _ => return None,
    };
    let anchor = match kind {
        RefKind::Equation => format!("$${content}$$"),
        RefKind::Figure | RefKind::Table => content.lines().next().unwrap_or_default().to_owned(),
    };
    (!content.is_empty()).then(|| Element {
        kind,
        labels: label.into_iter().collect(),
        content,
        anchor,
        preceding: String::new(),
        // An equation is its LaTeX; its crop is not its image.
        image: image.filter(|_| kind != RefKind::Equation).cloned(),
        page,
        bbox: block.bbox,
        ordinal: 0,
        block: 0,
        chunk_ordinal: 0,
        mentions: Vec::new(),
        description: None,
    })
}

/// Adds the next display equation of a run to it: one block per line, the labels in order and the
/// box grown; the page, image and anchor stay the run's first.
fn extend_run(run: &mut Element, next: Element) {
    run.content = format!("{}\n{}", run.content, next.content);
    run.labels.extend(next.labels);
    run.bbox = union(run.bbox, next.bbox);
}

/// The smallest box holding both (boxes of one page).
fn union(a: Option<[f64; 4]>, b: Option<[f64; 4]>) -> Option<[f64; 4]> {
    match (a, b) {
        (Some([a0, b0, a1, b1]), Some([c0, d0, c1, d1])) => Some([a0.min(c0), b0.min(d0), a1.max(c1), b1.max(d1)]),
        (bbox, None) | (None, bbox) => bbox,
    }
}

#[derive(Debug, Clone)]
pub(super) struct Unit {
    pub(super) kind: Kind,
    /// The block type of the block that started the unit; also the type of `head` and `repeat`.
    block_type: String,
    /// Prepended to every piece when the unit is split (a table's caption and header row).
    head: String,
    /// Prepended to every piece after the first (a statement's label line).
    repeat: String,
    parts: Vec<Part>,
    sep: &'static str,
    /// Footnotes; become the last part when the unit is finished.
    notes: Vec<Part>,
    pub(super) meta: Meta,
    pub(super) bibliography: bool,
    is_proof: bool,
    /// 0-based in document order, before placement moves floats.
    pub(super) id: usize,
    /// A float placed after the paragraph that mentions it: packed with that paragraph's chunk
    /// when both fit `max_chars`.
    pub(super) glued: bool,
}

impl Unit {
    fn new(kind: Kind, block_type: &str, sep: &'static str, meta: Meta) -> Self {
        Self {
            kind,
            block_type: block_type.to_owned(),
            head: String::new(),
            repeat: String::new(),
            parts: Vec::new(),
            sep,
            notes: Vec::new(),
            meta,
            bibliography: false,
            is_proof: false,
            id: 0,
            glued: false,
        }
    }

    fn paragraph(kind: Kind, block_type: &str, text: String, meta: Meta) -> Self {
        let mut unit = Self::new(kind, block_type, UNIT_SEPARATOR, meta);
        unit.parts.push(Part::text(text, block_type));
        unit
    }

    pub(super) fn text(&self) -> String {
        assemble(&self.head, self.sep, self.parts.iter().map(|part| part.text.as_str()))
    }

    /// The whole unit as typed parts: `text()` is their texts joined by the unit's separator.
    pub(super) fn whole(&self) -> ChunkUnit {
        self.assembled(&self.head, self.parts.iter())
    }

    /// `prefix` (typed as the unit) and `parts`, the way [`assemble`] joins them.
    fn assembled<'a>(&self, prefix: &str, parts: impl Iterator<Item = &'a Part>) -> ChunkUnit {
        let head = (!prefix.is_empty()).then(|| ChunkPart {
            block_type: self.block_type.clone(),
            text: prefix.to_owned(),
        });
        ChunkUnit {
            sep: self.sep,
            parts: head.into_iter().chain(parts.map(Part::chunk_part)).collect(),
            origin: self.id,
        }
    }

    /// Whether the unit ends in a prose paragraph that a continuation may extend.
    fn ends_in_text(&self) -> bool {
        matches!(self.kind, Kind::Text | Kind::Statement | Kind::Equation)
            && self.parts.last().is_some_and(|part| !part.math)
    }

    fn finish(&mut self) {
        let notes = std::mem::take(&mut self.notes);
        if let Some(first) = notes.first() {
            let text = notes.iter().map(|note| note.text.as_str()).collect::<Vec<_>>().join(LINE_SEPARATOR);
            self.parts.push(Part::text(text, &first.block_type));
        }
    }

    /// The unit cut into pieces of about `target_chars`: at part boundaries (paragraphs, list
    /// items, table rows, the text parts around an equation), and inside a part longer than
    /// `max_chars` at sentence, then whitespace, boundaries. Equations are never cut.
    pub(super) fn pieces(&self, config: &ChunkingConfig) -> Vec<ChunkUnit> {
        let budget = config.target_chars;
        let mut parts: Vec<Part> = Vec::new();
        for part in &self.parts {
            if !part.math && part.text.chars().count() > config.max_chars {
                parts.extend(
                    split_text(&part.text, budget, config.max_chars)
                        .into_iter()
                        .map(|piece| Part::text(piece, &part.block_type)),
                );
            } else {
                parts.push(part.clone());
            }
        }
        let later_prefix = join_nonempty(self.sep, [self.head.as_str(), self.repeat.as_str()]);
        let mut pieces = Vec::new();
        let mut current: Vec<&Part> = Vec::new();
        let mut current_chars = 0;
        let separator = self.sep.chars().count();
        for part in &parts {
            let length = part.text.chars().count();
            let prefix = if pieces.is_empty() {
                &self.head
            } else {
                &later_prefix
            };
            let prefix_chars = if prefix.is_empty() {
                0
            } else {
                prefix.chars().count() + separator
            };
            if !current.is_empty() && prefix_chars + current_chars + separator + length > budget {
                pieces.push(self.assembled(prefix, current.iter().copied()));
                current.clear();
                current_chars = 0;
            }
            current_chars += length
                + if current.is_empty() {
                    0
                } else {
                    separator
                };
            current.push(part);
        }
        if !current.is_empty() {
            let prefix = if pieces.is_empty() {
                &self.head
            } else {
                &later_prefix
            };
            pieces.push(self.assembled(prefix, current.iter().copied()));
        }
        pieces
    }
}

fn join_nonempty<'a>(sep: &str, items: impl IntoIterator<Item = &'a str>) -> String {
    items.into_iter().filter(|item| !item.is_empty()).collect::<Vec<_>>().join(sep)
}

/// `prefix` (when non-empty) followed by the parts, joined by `sep`. Empty parts are kept: they
/// are blank lines of code.
fn assemble<'a>(prefix: &'a str, sep: &str, parts: impl Iterator<Item = &'a str>) -> String {
    let mut items: Vec<&str> = Vec::new();
    if !prefix.is_empty() {
        items.push(prefix);
    }
    items.extend(parts);
    items.join(sep)
}

/// A run of units under one heading path.
pub(super) struct Section {
    pub(super) path: Vec<String>,
    pub(super) bibliography: bool,
    /// The front matter: what precedes the body of a document that opens with its title.
    pub(super) front_matter: bool,
    pub(super) units: Vec<Unit>,
}

/// The document with MinerU's block slips mended, read by both the units and the labels:
/// - a block lying mostly inside the box of a figure (`image`, `chart`) of its page is text drawn in
///   the figure (a panel letter, an axis label) and is removed;
/// - a text block that is only an equation number (`(13a)`), right after a display equation
///   without a tag, becomes that equation's `\tag`.
///
/// Blocks of the drop list are kept and skipped.
pub(super) fn normalize(document: &Document, config: &ChunkingConfig) -> Document {
    let mut pages: Vec<Page> = Vec::with_capacity(document.pages.len());
    // `(page, block)` in `pages` of the last kept block, when it is an untagged display equation.
    let mut untagged: Option<(usize, usize)> = None;
    for page in &document.pages {
        let figures: Vec<[f64; 4]> =
            page.blocks.iter().filter(|block| is_figure(block)).filter_map(|block| block.bbox).collect();
        let mut blocks: Vec<Block> = Vec::with_capacity(page.blocks.len());
        for block in &page.blocks {
            if config.drop.contains(&block.block_type) {
                blocks.push(block.clone());
                continue;
            }
            let inside = |figure: &[f64; 4]| block.bbox.is_some_and(|bbox| mostly_inside(bbox, *figure));
            if !is_figure(block) && block.block_type != "table" && figures.iter().any(inside) {
                continue;
            }
            let number = (block.block_type == "text").then(|| equation_number(&block.content)).flatten();
            if let (Some(number), Some((at_page, at_block))) = (number, untagged.take()) {
                let equation = if at_page == pages.len() {
                    blocks.get_mut(at_block)
                } else {
                    pages.get_mut(at_page).and_then(|page| page.blocks.get_mut(at_block))
                };
                if let Some(equation) = equation {
                    equation.content = format!("{} \\tag{{{number}}}", equation.content.trim_end());
                    continue;
                }
            }
            let latex = block.content.trim();
            untagged = (block.block_type == "equation" && !latex.is_empty() && defined_by(block).is_empty())
                .then_some((pages.len(), blocks.len()));
            blocks.push(block.clone());
        }
        pages.push(Page {
            page_idx: page.page_idx,
            blocks,
        });
    }
    Document {
        producer_version: document.producer_version.clone(),
        pages,
    }
}

fn is_figure(block: &Block) -> bool {
    matches!(block.block_type.as_str(), "image" | "chart")
}

/// Whether at least half of box `inner` lies inside box `outer`.
fn mostly_inside(inner: [f64; 4], outer: [f64; 4]) -> bool {
    let [x0, y0, x1, y1] = inner;
    let area = (x1 - x0) * (y1 - y0);
    let width = x1.min(outer[2]) - x0.max(outer[0]);
    let height = y1.min(outer[3]) - y0.max(outer[1]);
    area > 0.0 && width > 0.0 && height > 0.0 && width * height >= area / 2.0
}

static EQUATION_NUMBER: Lazy<Regex> = lazy_regex!(r"^\(\s*([A-Z]?\.?\d+(?:\.\d+)*[a-z]?)\s*\)$");

/// The label of a text that is only an equation number: `13a` for `(13a)`.
fn equation_number(text: &str) -> Option<String> {
    EQUATION_NUMBER.captures(text.trim()).and_then(|captures| captures.get(1)).map(|label| label.as_str().to_owned())
}

/// Builds the sections of a document: the element policy applied to every block.
pub(super) fn build_sections(document: &Document, config: &ChunkingConfig) -> Vec<Section> {
    let body = front_matter_end(document, config);
    let mut builder = Builder {
        config,
        sections: Vec::new(),
        headings: Vec::new(),
        units: Vec::new(),
        open_statement: false,
        after_equation: false,
        front_matter: body.is_some(),
    };
    for (page_index, page) in document.pages.iter().enumerate() {
        for (block_index, block) in page.blocks.iter().enumerate() {
            if builder.front_matter && body == Some((page_index, block_index)) {
                builder.flush();
                builder.front_matter = false;
            }
            builder.push(page.page_idx + 1, block);
        }
    }
    builder.flush();
    let mut sections = builder.sections;
    for (id, unit) in sections.iter_mut().flat_map(|section| &mut section.units).enumerate() {
        unit.id = id;
        for element in &mut unit.meta.elements {
            element.block = id;
        }
    }
    sections
}

/// Where the body starts when the document opens with its title (no heading before its first
/// `doc_title`): `(page, block)` of the first heading of the title's page, of an abstract heading
/// after it on that page, or of the first block after that page; `(pages, 0)` when nothing follows.
/// What precedes it is the front matter. `None` when the document does not open with a title.
fn front_matter_end(document: &Document, config: &ChunkingConfig) -> Option<(usize, usize)> {
    let kept = document.pages.iter().enumerate().flat_map(|(page_index, page)| {
        page.blocks.iter().enumerate().map(move |(block_index, block)| (page_index, block_index, block))
    });
    let mut title_page = None;
    let mut first_heading = None;
    for (page_index, block_index, block) in kept {
        if config.drop.contains(&block.block_type) {
            continue;
        }
        let heading = (block.block_type == "paragraph_title").then(|| clean_heading(&block.content));
        let heading = heading.filter(|title| !title.is_empty());
        match (title_page, heading) {
            (None, Some(_)) => return None,
            (None, None) => {
                if block.block_type == "doc_title" {
                    title_page = Some(page_index);
                }
            }
            (Some(title), _) if title != page_index => return Some(first_heading.unwrap_or((page_index, block_index))),
            (Some(_), Some(heading)) => match first_heading {
                None => first_heading = Some((page_index, block_index)),
                Some(_) if is_abstract_heading(&heading) => return Some((page_index, block_index)),
                Some(_) => {}
            },
            (Some(_), None) => {}
        }
    }
    title_page.map(|_| first_heading.unwrap_or((document.pages.len(), 0)))
}

struct Builder<'a> {
    config: &'a ChunkingConfig,
    sections: Vec<Section>,
    /// `(depth, title)` of the enclosing headings.
    headings: Vec<(u8, String)>,
    /// Units of the current section.
    units: Vec<Unit>,
    /// The last unit is a statement that has not reached its end marker.
    open_statement: bool,
    /// The last kept block was a display equation with LaTeX: a next one continues its run.
    after_equation: bool,
    /// Blocks are front matter: titles in it are text and open no section.
    front_matter: bool,
}

impl Builder<'_> {
    fn push(&mut self, page: u32, block: &Block) {
        let block_type = block.block_type.as_str();
        if self.config.drop.iter().any(|dropped| dropped == block_type) {
            return;
        }
        let after_equation = std::mem::take(&mut self.after_equation);
        if self.front_matter && matches!(block_type, "doc_title" | "paragraph_title") {
            let title = clean_heading(&block.content);
            if !title.is_empty() {
                let line = Block {
                    content: title,
                    ..block.clone()
                };
                self.text(page, &line, false);
            }
            return;
        }
        match block_type {
            "doc_title" => {
                self.flush();
                self.headings.clear();
            }
            "paragraph_title" => self.heading(block),
            "equation" => self.equation(page, block, after_equation),
            "list" => self.list(page, block),
            "table" => self.table(page, block),
            "image" | "chart" => self.figure(page, block),
            "code" | "algorithm" => self.code(page, block),
            "page_footnote" => self.footnote(page, block),
            "ref_text" => {
                if self.config.bibliography != BibliographyPolicy::Drop {
                    self.text(page, block, true);
                }
            }
            _ => self.text(page, block, false),
        }
    }

    fn heading(&mut self, block: &Block) {
        self.flush();
        let title = clean_heading(&block.content);
        if title.is_empty() {
            return;
        }
        let depth = heading_depth(&title, block.level);
        self.headings.retain(|(existing, _)| *existing < depth);
        self.headings.push((depth, title));
    }

    /// Closes the current section.
    fn flush(&mut self) {
        self.open_statement = false;
        let mut units = std::mem::take(&mut self.units);
        if units.is_empty() {
            return;
        }
        let path: Vec<String> = self.headings.iter().map(|(_, title)| title.clone()).collect();
        let bibliography = path.last().is_some_and(|title| is_bibliography_heading(title));
        if bibliography && self.config.bibliography == BibliographyPolicy::Drop {
            return;
        }
        for unit in &mut units {
            unit.finish();
        }
        self.sections.push(Section {
            path,
            bibliography,
            front_matter: self.front_matter,
            units,
        });
    }

    fn text(&mut self, page: u32, block: &Block, bibliography: bool) {
        let text = full_text(block);
        let meta = Meta::of(page, block);
        if text.is_empty() {
            if !meta.images.is_empty() {
                self.attach_to_last(&meta);
            }
            return;
        }
        if (block.continues_prev || self.continues_sentence(&text, bibliography)) && self.join_previous(&text, &meta) {
            return;
        }
        let block_type = block.block_type.as_str();
        if let Some((label, is_proof)) = statement_label(&text) {
            let mut unit = Unit::paragraph(Kind::Statement, block_type, text.clone(), meta);
            unit.repeat = label;
            unit.is_proof = is_proof;
            unit.bibliography = bibliography;
            self.units.push(unit);
            self.open_statement = !ends_statement(&text);
            return;
        }
        if self.open_statement {
            self.append(Part::text(text, block_type), &meta);
            self.update_open();
        } else if self.continues_equation(&text) {
            self.append(Part::text(text, block_type), &meta);
        } else {
            let mut unit = Unit::paragraph(Kind::Text, block_type, text, meta);
            unit.bibliography = bibliography;
            self.units.push(unit);
        }
    }

    /// A `continues_prev` block extends the previous paragraph, whatever page it was on.
    fn join_previous(&mut self, text: &str, meta: &Meta) -> bool {
        let Some(unit) = self.last_flow_mut().filter(|unit| unit.ends_in_text()) else {
            return false;
        };
        let Some(part) = unit.parts.last_mut() else {
            return false;
        };
        part.text = format!("{} {text}", part.text.trim_end());
        unit.meta.absorb(meta);
        self.update_open();
        true
    }

    /// Whether `text` continues the last paragraph of the flow although MinerU did not mark it (a
    /// sentence broken by a page or a float): it starts lowercase and the paragraph ends without
    /// terminal punctuation or a colon.
    fn continues_sentence(&self, text: &str, bibliography: bool) -> bool {
        text.chars().next().is_some_and(char::is_lowercase)
            && self.last_flow().is_some_and(|unit| {
                unit.bibliography == bibliography
                    && unit.ends_in_text()
                    && unit.parts.last().is_some_and(|part| !ends_sentence(&part.text))
            })
    }

    /// The last unit of the text flow. Tables and figures are floats: MinerU places them where
    /// they sit on the page, often inside a paragraph, so joins and groups look past them.
    fn flow_index(&self) -> Option<usize> {
        self.units.iter().rposition(|unit| !unit.kind.is_solo())
    }

    fn last_flow(&self) -> Option<&Unit> {
        self.flow_index().and_then(|index| self.units.get(index))
    }

    fn last_flow_mut(&mut self) -> Option<&mut Unit> {
        self.flow_index().and_then(|index| self.units.get_mut(index))
    }

    fn update_open(&mut self) {
        if self.open_statement
            && self.last_flow().and_then(|unit| unit.parts.last()).is_some_and(|part| ends_statement(&part.text))
        {
            self.open_statement = false;
        }
    }

    fn append(&mut self, part: Part, meta: &Meta) {
        if let Some(unit) = self.last_flow_mut() {
            unit.parts.push(part);
            unit.meta.absorb(meta);
        }
    }

    fn attach_to_last(&mut self, meta: &Meta) {
        if let Some(unit) = self.units.last_mut() {
            unit.meta.absorb(&Meta {
                defines: Vec::new(),
                ..meta.clone()
            });
        }
    }

    fn continues_equation(&self, text: &str) -> bool {
        self.last_flow().is_some_and(|unit| {
            unit.kind == Kind::Equation && unit.parts.last().is_some_and(|part| part.math) && is_continuation(text)
        })
    }

    fn equation(&mut self, page: u32, block: &Block, after_equation: bool) {
        let latex = block.content.trim();
        self.after_equation = !latex.is_empty();
        let meta = Meta::of(page, block);
        let text = if latex.is_empty() {
            if meta.images.is_empty() {
                return;
            }
            "[equation]".to_owned()
        } else {
            format!("$${latex}$$")
        };
        let part = Part::math(text, &block.block_type);
        // After an equation, or after one sentence that both continues it and leads into this one.
        let continues_group = self.last_flow().is_some_and(|unit| {
            unit.kind == Kind::Equation
                && unit
                    .parts
                    .last()
                    .is_some_and(|last| last.math || (sentences(&last.text).len() == 1 && absorbs_whole(&last.text)))
        });
        if self.open_statement || continues_group {
            let mut meta = meta;
            // Right after another display equation, with no block between: the same run.
            if let Some(unit) = self.last_flow_mut().filter(|_| after_equation)
                && unit.parts.last().is_some_and(|last| last.math)
                && let Some(run) = unit.meta.elements.last_mut().filter(|run| run.kind == RefKind::Equation)
                && let Some(next) = meta.elements.pop()
            {
                extend_run(run, next);
            }
            self.append(part, &meta);
            return;
        }
        let mut unit = Unit::new(Kind::Equation, &block.block_type, UNIT_SEPARATOR, Meta::default());
        let mut position = self.units.len();
        if let Some((intro, intro_type, intro_meta, at)) = self.take_intro() {
            unit.parts.push(Part::text(intro, &intro_type));
            unit.meta = intro_meta;
            position = at;
        }
        unit.meta.absorb(&meta);
        unit.parts.push(part);
        // Placed right after its introduction, ahead of any float that interrupted the text.
        self.units.insert(position, unit);
    }

    /// The text that introduces a following equation: the preceding paragraph when it ends with a
    /// colon or without terminal punctuation, otherwise its last sentence (the rest stays a unit);
    /// after an equation group, the last sentence of the text that continues it. Also returns the
    /// position where the equation group belongs.
    fn take_intro(&mut self) -> Option<(String, String, Meta, usize)> {
        let index = self.flow_index()?;
        let last = self.units.get(index)?;
        if last.kind == Kind::Equation && last.notes.is_empty() {
            let part = last.parts.last().filter(|part| !part.math)?;
            let all = sentences(&part.text);
            let sentence = all.last().filter(|_| all.len() > 1)?;
            let cut = part.text.len() - sentence.len();
            let meta = Meta {
                pages: last.meta.pages.last().copied().into_iter().collect(),
                block_types: vec![part.block_type.clone()],
                ..Meta::default()
            };
            let (intro, block_type) = (part.text[cut..].trim().to_owned(), part.block_type.clone());
            let part = self.units.get_mut(index)?.parts.last_mut()?;
            part.text = part.text[..cut].trim_end().to_owned();
            return Some((intro, block_type, meta, index + 1));
        }
        if last.kind != Kind::Text || last.bibliography || !last.notes.is_empty() || last.parts.len() != 1 {
            return None;
        }
        let text = last.parts.first()?.text.clone();
        let block_type = last.parts.first()?.block_type.clone();
        let split = if absorbs_whole(&text) {
            None
        } else {
            let all = sentences(&text);
            all.last().filter(|_| all.len() > 1).map(|sentence| text.len() - sentence.len())
        };
        let Some(cut) = split else {
            let unit = self.units.remove(index);
            return Some((text, block_type, unit.meta, index));
        };
        let unit = self.units.get_mut(index)?;
        unit.parts.first_mut()?.text = text[..cut].trim_end().to_owned();
        Some((text[cut..].trim().to_owned(), block_type, unit.meta.clone(), index + 1))
    }

    fn list(&mut self, page: u32, block: &Block) {
        let items = list_items(&block.content);
        let meta = Meta::of(page, block);
        if items.is_empty() {
            return;
        }
        if self.open_statement {
            self.append(Part::text(items.join(LINE_SEPARATOR), &block.block_type), &meta);
            return;
        }
        let mut unit = Unit::new(Kind::List, &block.block_type, LINE_SEPARATOR, meta);
        unit.head = note_lines(&block.captions).join(LINE_SEPARATOR);
        unit.parts = items.into_iter().map(|item| Part::text(item, &block.block_type)).collect();
        unit.notes = note_parts(block);
        self.units.push(unit);
    }

    fn table(&mut self, page: u32, block: &Block) {
        let markdown = table::to_markdown(&block.content);
        let lines: Vec<&str> = markdown.lines().collect();
        let header_rows = if lines.get(1).is_some_and(|line| is_separator(line)) {
            2
        } else {
            0
        };
        let (header, rows) = lines.split_at(header_rows.min(lines.len()));
        let captions = note_lines(&block.captions);
        let mut unit = Unit::new(Kind::Table, &block.block_type, LINE_SEPARATOR, Meta::of(page, block));
        unit.head =
            captions.iter().map(String::as_str).chain(header.iter().copied()).collect::<Vec<_>>().join(LINE_SEPARATOR);
        unit.parts = rows.iter().map(|row| Part::text(*row, &block.block_type)).collect();
        unit.notes = note_parts(block);
        if unit.head.is_empty() && unit.parts.is_empty() && unit.notes.is_empty() {
            self.attach_to_last(&unit.meta);
            return;
        }
        self.units.push(unit);
    }

    fn figure(&mut self, page: u32, block: &Block) {
        let meta = Meta::of(page, block);
        let lines: Vec<String> = note_lines(&block.captions).into_iter().chain(note_lines(&block.footnotes)).collect();
        if lines.is_empty() {
            // A figure without captions only contributes its image.
            self.attach_to_last(&meta);
            return;
        }
        let parts = lines.into_iter().map(|line| Part::text(line, &block.block_type));
        if let Some(unit) =
            self.units.last_mut().filter(|unit| unit.kind == Kind::Figure && unit.meta.pages.last() == Some(&page))
        {
            unit.parts.extend(parts);
            // Panels before a labelled caption (`(a)`, `(b)`, then `Figure 3. ...`) are one figure.
            let mut meta = meta;
            if let Some(open) = unit.meta.elements.last_mut().filter(|open| open.labels.is_empty())
                && let Some(panel) = meta.elements.pop()
            {
                merge_panel(open, panel);
            }
            unit.meta.absorb(&meta);
            return;
        }
        let mut unit = Unit::new(Kind::Figure, &block.block_type, LINE_SEPARATOR, meta);
        unit.parts = parts.collect();
        self.units.push(unit);
    }

    fn code(&mut self, page: u32, block: &Block) {
        self.open_statement = false;
        let meta = Meta::of(page, block);
        let content = block.content.trim_matches('\n').trim_end();
        if content.is_empty() && block.captions.is_empty() {
            return;
        }
        let mut unit = Unit::new(Kind::Code, &block.block_type, LINE_SEPARATOR, meta);
        unit.head = note_lines(&block.captions).join(LINE_SEPARATOR);
        unit.parts = content.lines().map(|line| Part::text(line.trim_end(), &block.block_type)).collect();
        unit.notes = note_parts(block);
        self.units.push(unit);
    }

    /// Footnotes go to the most recent text unit of their page; without one they start a unit.
    fn footnote(&mut self, page: u32, block: &Block) {
        let text = block.content.trim();
        if text.is_empty() {
            return;
        }
        let meta = Meta::of(page, block);
        let target = self
            .units
            .iter_mut()
            .rev()
            .find(|unit| matches!(unit.kind, Kind::Text | Kind::Statement))
            .filter(|unit| unit.meta.pages.contains(&page));
        if let Some(unit) = target {
            unit.notes.push(Part::text(text, &block.block_type));
            unit.meta.absorb(&meta);
        } else {
            self.open_statement = false;
            self.units.push(Unit::paragraph(Kind::Text, &block.block_type, text.to_owned(), meta));
        }
    }
}

/// Adds a figure's next panel to it: the captions are joined, and the label, image and box are the
/// panel's when it carries the label (its caption names the figure), the box otherwise grows.
fn merge_panel(figure: &mut Element, panel: Element) {
    figure.content = format!("{}{LINE_SEPARATOR}{}", figure.content, panel.content);
    if !panel.labels.is_empty() {
        figure.labels = panel.labels;
        figure.image = panel.image.or(figure.image.take());
    }
    figure.bbox = union(figure.bbox, panel.bbox);
}

/// A proof directly after its statement joins it when both fit `max_chars`.
pub(super) fn join_proofs(units: Vec<Unit>, max_chars: usize) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::with_capacity(units.len());
    for unit in units {
        if let Some(statement) = out.last_mut()
            && unit.is_proof
            && statement.kind == Kind::Statement
            && !statement.is_proof
            && statement.text().chars().count() + UNIT_SEPARATOR.len() + unit.text().chars().count() <= max_chars
        {
            statement.parts.extend(unit.parts);
            statement.meta.absorb(&unit.meta);
            continue;
        }
        out.push(unit);
    }
    out
}

/// The block's content followed by its non-empty captions and footnotes.
fn full_text(block: &Block) -> String {
    std::iter::once(block.content.trim().to_owned())
        .chain(note_lines(&block.captions))
        .chain(note_lines(&block.footnotes))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(LINE_SEPARATOR)
}

fn note_lines(notes: &[Note]) -> Vec<String> {
    notes.iter().map(|note| note.content.trim().to_owned()).filter(|line| !line.is_empty()).collect()
}

/// A block's footnotes as parts typed with the block's type.
fn note_parts(block: &Block) -> Vec<Part> {
    note_lines(&block.footnotes).into_iter().map(|line| Part::text(line, &block.block_type)).collect()
}

fn is_separator(line: &str) -> bool {
    line.contains("---") && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

/// List items: lines that start with a bullet or number; other lines continue the previous item.
/// Without any marker every line is an item.
fn list_items(content: &str) -> Vec<String> {
    let lines: Vec<&str> = content.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    if !lines.iter().any(|line| starts_item(line)) {
        return lines.into_iter().map(str::to_owned).collect();
    }
    let mut items: Vec<String> = Vec::new();
    for line in lines {
        match items.last_mut() {
            Some(item) if !starts_item(line) => {
                item.push(' ');
                item.push_str(line);
            }
            _ => items.push(line.to_owned()),
        }
    }
    items
}

static ITEM_START: Lazy<Regex> =
    lazy_regex!(r"^(?:[-*+\u{2022}\u{2013}]\s|\d{1,3}[.)]\s|\(?[A-Za-z0-9ivxIVX]{1,4}\)\s)");

fn starts_item(line: &str) -> bool {
    ITEM_START.is_match(line)
}

// --- equation context ---

/// Closing punctuation that may follow a sentence's full stop.
const CLOSERS: &[char] = &[')', ']', '}', '"', '\'', '\u{201d}', '\u{2019}', '*', '_', '$'];

/// Whether a paragraph before an equation belongs to it entirely: it ends with a colon or has no
/// terminal punctuation.
fn absorbs_whole(text: &str) -> bool {
    let trimmed = text.trim_end();
    if trimmed.ends_with(':') {
        return true;
    }
    !trimmed.trim_end_matches(CLOSERS).ends_with(['.', '!', '?', '\u{3002}'])
}

/// Whether a paragraph ends with terminal punctuation or a colon.
fn ends_sentence(text: &str) -> bool {
    text.trim_end().trim_end_matches(CLOSERS).ends_with(['.', '!', '?', ':', '\u{3002}'])
}

static CONTINUATION: Lazy<Regex> = lazy_regex!(r"(?i)^(?:where|with|here|in which|for|and|such that)\b");

/// Whether text after an equation continues it: it starts lowercase or with a defining word.
fn is_continuation(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_lowercase) || CONTINUATION.is_match(text)
}

// --- statements ---

static STATEMENT: Lazy<Regex> = lazy_regex!(
    r"^[*_\s]*((?:Theorem|Lemma|Proposition|Corollary|Definition|Remark|Example|Conjecture|Claim|Assumption|Axiom)(?:\s+(?:\d+(?:\.\d+)*[a-z]?|[A-Z]\.\d+(?:\.\d+)*|[IVXL]+))?(?:\s*\([^)\n]{0,80}\))?|Proof(?:\s+of\s+[^.:\n]{1,60}|\s*\([^)\n]{0,80}\))?)[*_\s]*[.:]"
);

/// The label line (`Theorem 2.1.`) and whether it is a proof, when the text starts a statement.
fn statement_label(text: &str) -> Option<(String, bool)> {
    let captures = STATEMENT.captures(text)?;
    let whole = captures.get(0)?.as_str();
    let label = captures.get(1)?.as_str();
    let line: String = whole.chars().filter(|c| !matches!(c, '*' | '_')).collect::<String>().trim().to_owned();
    Some((line, label.starts_with("Proof")))
}

/// Whether a block closes the statement it belongs to.
fn ends_statement(text: &str) -> bool {
    let trimmed = text.trim_end();
    ["\u{220e}", "\u{25a1}", "\u{25a0}", "Q.E.D.", "\\square$", "\\Box$", "\\blacksquare$"]
        .iter()
        .any(|marker| trimmed.ends_with(marker))
}

// --- headings ---

/// Strips Markdown emphasis wrappers and leading `#` markers from a heading.
pub(super) fn clean_heading(content: &str) -> String {
    let trimmed = content.trim().trim_start_matches('#').trim();
    let unwrapped = trimmed.strip_prefix("**").and_then(|rest| rest.strip_suffix("**")).unwrap_or(trimmed);
    unwrapped.trim().to_owned()
}

static CONTAINER_NUMBERING: Lazy<Regex> =
    lazy_regex!(r"(?i)^(?:(?:chapter|part)\s+(?:\d+|[ivxlc]+|[a-z])\b|appendix\b)");
static ARABIC_NUMBERING: Lazy<Regex> = lazy_regex!(r"^(\d+(?:\.\d+)*)\.?(?:\s|$)");
static LETTER_NUMBERING: Lazy<Regex> = lazy_regex!(r"^([A-Z](?:\.\d+)+)\.?(?:\s|$)");
static SINGLE_NUMBERING: Lazy<Regex> = lazy_regex!(r"^[A-Z]{1,4}\.(?:\s|$)");

/// Heading depth, 1 for a top-level section. MinerU reports every `paragraph_title` at level 2,
/// so the depth comes from the numbering: `2` and `IV.` are 1, `2.1` and `A.1` are 2, `2.1.3` is 3;
/// `Chapter 6`, `Part II` and `Appendix A` are 0. Unnumbered headings use the reported level
/// relative to `paragraph_title`.
pub(super) fn heading_depth(title: &str, level: Option<u8>) -> u8 {
    let components = |pattern: &Lazy<Regex>, separator: char| -> Option<u8> {
        let captures = pattern.captures(title)?;
        let count = captures.get(1)?.as_str().split(separator).count();
        Some(u8::try_from(count).unwrap_or(u8::MAX))
    };
    if CONTAINER_NUMBERING.is_match(title) {
        return 0;
    }
    if let Some(depth) = components(&ARABIC_NUMBERING, '.').or_else(|| components(&LETTER_NUMBERING, '.')) {
        return depth;
    }
    if SINGLE_NUMBERING.is_match(title) {
        return 1;
    }
    level.unwrap_or(2).saturating_sub(1).max(1)
}

/// Section titles (lowercase, numbering removed) that introduce a bibliography.
const BIBLIOGRAPHY_HEADINGS: &[&str] =
    &["references", "bibliography", "literature cited", "works cited", "literatur", "r\u{e9}f\u{e9}rences"];

pub(super) fn is_bibliography_heading(heading: &str) -> bool {
    BIBLIOGRAPHY_HEADINGS.contains(&normalized_heading(heading).as_str())
}

/// Whether a heading (lowercase, numbering removed) is `abstract` or `summary`.
fn is_abstract_heading(heading: &str) -> bool {
    matches!(normalized_heading(heading).as_str(), "abstract" | "summary")
}

/// Lowercased heading without leading arabic (`7.`, `2.1`) or roman (`VII.`) numbering.
fn normalized_heading(heading: &str) -> String {
    let lowered = heading.trim().to_lowercase();
    let rest = lowered.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').trim_start();
    let rest = match rest.split_once(char::is_whitespace) {
        Some((first, tail)) => {
            let numeral = first.trim_end_matches(['.', ')', ':']);
            if !numeral.is_empty() && numeral.chars().all(|c| "ivxlcdm".contains(c)) {
                tail.trim_start()
            } else {
                rest
            }
        }
        None => rest,
    };
    rest.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_depth_comes_from_numbering() {
        for (title, depth) in [
            ("2 Methods", 1),
            ("2. Background", 1),
            ("2.1 Data", 2),
            ("2.1. Averages of Sub-Gaussian Variables", 2),
            ("2.1.3 Details", 3),
            ("A.1. Properties", 2),
            ("A.2.1. Proof of Proposition 2", 3),
            ("IV. RESULTS", 1),
            ("A. Appendix", 1),
            ("A Note on Estimators", 1),
            ("Chapter 6 Special Numbers", 0),
            ("Part II", 0),
            ("Appendix A. Appendix", 0),
            ("APPENDIX: ASYMPTOTIC ERRORS", 0),
            ("Part of the Story", 1),
            ("Abstract", 1),
        ] {
            assert_eq!(heading_depth(title, Some(2)), depth, "{title}");
        }
        assert_eq!(heading_depth("Unnumbered", Some(3)), 2, "reported level is relative to paragraph_title");
        assert_eq!(heading_depth("Unnumbered", None), 1);
    }

    #[test]
    fn statement_labels_are_case_sensitive_and_need_a_terminator() {
        let label = statement_label;
        assert_eq!(label("Theorem 2.1. Let x be"), Some(("Theorem 2.1.".to_owned(), false)));
        assert_eq!(label("**Lemma 3 (Main).** Then"), Some(("Lemma 3 (Main).".to_owned(), false)));
        assert_eq!(label("Proof. Immediate."), Some(("Proof.".to_owned(), true)));
        assert_eq!(label("Proof of Theorem 2. Let"), Some(("Proof of Theorem 2.".to_owned(), true)));
        assert_eq!(label("Example: a coin"), Some(("Example:".to_owned(), false)));
        assert_eq!(label("theorem 2. lower case"), None);
        assert_eq!(label("Example of a long sentence that is prose."), None);
        assert_eq!(label("The Theorem 2. is"), None);
    }

    #[test]
    fn list_items_merge_wrapped_lines() {
        assert_eq!(list_items("- one\ncontinued\n- two"), ["- one continued", "- two"]);
        assert_eq!(list_items("1. a\n2) b"), ["1. a", "2) b"]);
        assert_eq!(list_items("plain\nlines\n"), ["plain", "lines"]);
    }

    #[test]
    fn intro_and_continuation_rules() {
        assert!(absorbs_whole("The estimator is defined as"));
        assert!(absorbs_whole("We have:"));
        assert!(!absorbs_whole("This is done."));
        assert!(!absorbs_whole("It holds (see [3])."));
        assert!(is_continuation("where $n$ is"));
        assert!(is_continuation("Where n is"));
        assert!(is_continuation("such that x"));
        assert!(!is_continuation("The next claim"));
        assert!(!is_continuation("Forecasts are"));
    }
}
