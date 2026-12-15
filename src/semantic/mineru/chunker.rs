//! Structure-aware chunker over parsed MinerU blocks.
//!
//! Blocks are processed in page and reading order while a heading stack tracks
//! the section path. Every heading starts a new chunk; other blocks are packed
//! up to [`SOFT_LIMIT`] characters. A block longer than [`HARD_LIMIT`] is split
//! at sentence, then whitespace, boundaries. Tables, equations and code stay
//! whole when they fit [`HARD_LIMIT`]. Captions and footnotes are appended to
//! their block. The output is deterministic for a given input and
//! [`CHUNKER_VERSION`].

use super::document::{Block, Document, Note, Page};

/// Bumped whenever chunk boundaries or chunk contents change.
pub(crate) const CHUNKER_VERSION: &str = "2";

const SOFT_LIMIT: usize = 1800;
const HARD_LIMIT: usize = 3000;
const BLOCK_SEPARATOR: &str = "\n\n";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChunkBox {
    /// 1-based page number.
    pub(crate) page: u32,
    pub(crate) bbox: [f64; 4],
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
    /// The chunk belongs to a bibliography: a `ref_text` block, or a bibliography heading.
    pub(crate) bibliography: bool,
}

/// The contextualised text sent to the embedding endpoint: item title, heading
/// path joined by ` > `, a blank line, then the chunk text. Empty parts are omitted.
pub(crate) fn embed_text(title: &str, chunk: &Chunk) -> String {
    let path = chunk.heading_path.join(" > ");
    let header: Vec<&str> = [title.trim(), path.as_str()].into_iter().filter(|part| !part.is_empty()).collect();
    if header.is_empty() {
        chunk.text.clone()
    } else {
        format!("{}\n\n{}", header.join("\n"), chunk.text)
    }
}

/// One page as Markdown: its blocks in reading order separated by blank lines, headings as
/// `#`-prefixed lines by level. Page furniture is already dropped by the parser.
pub(crate) fn page_markdown(page: &Page) -> String {
    page.blocks
        .iter()
        .map(|block| match heading_level(block) {
            Some(level) => format!("{} {}", "#".repeat(usize::from(level.min(6))), clean_heading(&block.content)),
            None => block_text(block),
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(BLOCK_SEPARATOR)
}

/// Chunks a parsed document.
pub(crate) fn chunk_document(document: &Document) -> Vec<Chunk> {
    let mut state = State::default();
    for page in &document.pages {
        for block in &page.blocks {
            state.push_block(page.page_idx + 1, block);
        }
    }
    state.flush();
    state.chunks
}

#[derive(Default)]
struct State {
    chunks: Vec<Chunk>,
    /// `(level, title)` stack of the enclosing headings.
    headings: Vec<(u8, String)>,
    current: Option<Chunk>,
}

impl State {
    fn heading_path(&self) -> Vec<String> {
        self.headings.iter().map(|(_, title)| title.clone()).collect()
    }

    fn flush(&mut self) {
        if let Some(mut chunk) = self.current.take() {
            chunk.ordinal = self.chunks.len();
            chunk.bibliography = is_bibliography(&chunk);
            self.chunks.push(chunk);
        }
    }

    fn push_block(&mut self, page: u32, block: &Block) {
        if let Some(level) = heading_level(block) {
            self.flush();
            let title = clean_heading(&block.content);
            self.headings.retain(|(existing, _)| *existing < level);
            if !title.is_empty() {
                self.headings.push((level, title));
            }
            return;
        }
        let text = block_text(block);
        if text.is_empty() {
            // Image-only blocks (flash-tier equations) add their image, page and
            // box to the current chunk but never create a chunk of their own.
            let meta = BlockMeta::new(page, block);
            if meta.image.is_some() {
                self.attach(&meta);
            }
            return;
        }
        let length = text.chars().count();
        let meta = BlockMeta::new(page, block);
        if length > HARD_LIMIT {
            self.flush();
            for piece in split_text(&text, SOFT_LIMIT) {
                self.start_chunk();
                self.append(&piece, &meta);
                self.flush();
            }
            return;
        }
        let fits = self
            .current
            .as_ref()
            .is_some_and(|chunk| chunk.text.chars().count() + BLOCK_SEPARATOR.len() + length <= SOFT_LIMIT);
        if !fits {
            self.flush();
            self.start_chunk();
        }
        self.append(&text, &meta);
    }

    fn start_chunk(&mut self) {
        self.current = Some(Chunk {
            text: String::new(),
            heading_path: self.heading_path(),
            pages: Vec::new(),
            block_types: Vec::new(),
            boxes: Vec::new(),
            images: Vec::new(),
            ordinal: 0,
            bibliography: false,
        });
    }

    fn append(&mut self, text: &str, meta: &BlockMeta) {
        let Some(chunk) = self.current.as_mut() else {
            return;
        };
        if !chunk.text.is_empty() {
            chunk.text.push_str(BLOCK_SEPARATOR);
        }
        chunk.text.push_str(text);
        self.attach(meta);
    }

    /// Records a block's page, type, boxes and image on the current chunk.
    fn attach(&mut self, meta: &BlockMeta) {
        let Some(chunk) = self.current.as_mut() else {
            return;
        };
        if let Err(position) = chunk.pages.binary_search(&meta.page) {
            chunk.pages.insert(position, meta.page);
        }
        if !chunk.block_types.contains(&meta.block_type) {
            chunk.block_types.push(meta.block_type.clone());
        }
        for bbox in &meta.boxes {
            let chunk_box = ChunkBox {
                page: meta.page,
                bbox: *bbox,
            };
            if !chunk.boxes.contains(&chunk_box) {
                chunk.boxes.push(chunk_box);
            }
        }
        if let Some(image) = &meta.image
            && !chunk.images.contains(image)
        {
            chunk.images.push(image.clone());
        }
    }
}

struct BlockMeta {
    page: u32,
    block_type: String,
    boxes: Vec<[f64; 4]>,
    image: Option<String>,
}

impl BlockMeta {
    fn new(page: u32, block: &Block) -> Self {
        let boxes = block
            .bbox
            .into_iter()
            .chain(block.captions.iter().chain(&block.footnotes).filter_map(|note| note.bbox))
            .collect();
        let image = block
            .image_source
            .as_deref()
            .filter(|source| !source.is_empty() && !source.starts_with("data:"))
            .map(str::to_owned);
        Self {
            page,
            block_type: block.block_type.clone(),
            boxes,
            image,
        }
    }
}

fn heading_level(block: &Block) -> Option<u8> {
    match block.block_type.as_str() {
        "doc_title" => Some(block.level.unwrap_or(1).max(1)),
        "paragraph_title" => Some(block.level.unwrap_or(2).max(1)),
        _ => None,
    }
}

/// Section titles (lowercase, numbering removed) that introduce a bibliography.
const BIBLIOGRAPHY_HEADINGS: &[&str] =
    &["references", "bibliography", "literature cited", "works cited", "literatur", "références"];

/// Whether a chunk is part of a bibliography: it holds a `ref_text` block or its nearest heading
/// is a bibliography title such as `7. References`.
fn is_bibliography(chunk: &Chunk) -> bool {
    chunk.block_types.iter().any(|block_type| block_type == "ref_text")
        || chunk
            .heading_path
            .last()
            .is_some_and(|heading| BIBLIOGRAPHY_HEADINGS.contains(&normalized_heading(heading).as_str()))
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

/// Strips Markdown emphasis wrappers and leading `#` markers from a heading.
fn clean_heading(content: &str) -> String {
    let trimmed = content.trim().trim_start_matches('#').trim();
    let unwrapped = trimmed.strip_prefix("**").and_then(|rest| rest.strip_suffix("**")).unwrap_or(trimmed);
    unwrapped.trim().to_owned()
}

/// The block's content followed by its non-empty captions and footnotes.
fn block_text(block: &Block) -> String {
    let notes = |notes: &'_ [Note]| notes.iter().map(|note| note.content.trim().to_owned()).collect::<Vec<_>>();
    std::iter::once(block.content.trim().to_owned())
        .chain(notes(&block.captions))
        .chain(notes(&block.footnotes))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits `text` into pieces of at most `limit` characters: greedily packed
/// sentences, with over-long sentences split at whitespace and, as a last
/// resort, at the character limit.
fn split_text(text: &str, limit: usize) -> Vec<String> {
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

/// Sentence slices (terminator and trailing whitespace included); newlines
/// also end a slice so table rows and code lines are natural boundaries.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        let end = index + ch.len_utf8();
        let terminator = matches!(ch, '.' | '!' | '?' | '\u{3002}' | '\u{ff01}' | '\u{ff1f}');
        let boundary = ch == '\n' || (terminator && chars.peek().is_none_or(|(_, next)| next.is_whitespace()));
        if boundary {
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
    use crate::semantic::mineru::document::{self, Page};

    fn block(block_type: &str, content: &str) -> Block {
        Block {
            block_type: block_type.to_owned(),
            content: content.to_owned(),
            level: None,
            bbox: None,
            image_source: None,
            captions: Vec::new(),
            footnotes: Vec::new(),
        }
    }

    fn heading(level: u8, title: &str) -> Block {
        Block {
            level: Some(level),
            ..block(
                if level == 1 {
                    "doc_title"
                } else {
                    "paragraph_title"
                },
                title,
            )
        }
    }

    fn one_page(blocks: Vec<Block>) -> Document {
        Document {
            producer_version: None,
            pages: vec![Page {
                page_idx: 0,
                blocks,
            }],
        }
    }

    fn fixture_chunks() -> Vec<Chunk> {
        let parsed = document::parse(include_bytes!("fixtures/structured_content.json")).expect("fixture");
        chunk_document(&parsed)
    }

    #[test]
    fn headings_split_sections_and_build_the_path() {
        let chunks = chunk_document(&one_page(vec![
            heading(2, "2 Methods"),
            block("text", "First paragraph."),
            block("text", "Second paragraph."),
            heading(2, "3 Results"),
            block("text", "Result text."),
        ]));
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].heading_path, vec!["2 Methods"]);
        assert_eq!(chunks[0].text, "First paragraph.\n\nSecond paragraph.");
        assert_eq!(chunks[1].heading_path, vec!["3 Results"]);
        assert!(!chunks[1].text.contains("paragraph"));
        assert_eq!(chunks.iter().map(|chunk| chunk.ordinal).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn image_only_blocks_join_the_current_chunk_without_creating_one() {
        let image = |name: &str| Block {
            image_source: Some(name.to_owned()),
            bbox: Some([0.1, 0.2, 0.3, 0.4]),
            ..block("equation", "")
        };
        let chunks = chunk_document(&one_page(vec![
            image("images/orphan.png"),
            heading(2, "Math"),
            block("text", "Before."),
            image("images/eq1.png"),
            heading(2, "Next"),
            image("images/orphan2.png"),
        ]));
        assert_eq!(chunks.len(), 1, "image-only blocks never start a chunk");
        assert_eq!(chunks[0].text, "Before.");
        assert_eq!(chunks[0].images, vec!["images/eq1.png"]);
        assert_eq!(chunks[0].boxes.len(), 1);
        assert_eq!(chunks[0].block_types, vec!["text", "equation"]);
    }

    #[test]
    fn nested_headings_pop_by_level() {
        let chunks = chunk_document(&one_page(vec![
            heading(1, "Title"),
            heading(2, "A"),
            heading(3, "A.1"),
            block("text", "x"),
            heading(3, "A.2"),
            block("text", "y"),
            heading(2, "B"),
            block("text", "z"),
        ]));
        let paths: Vec<_> = chunks.iter().map(|chunk| chunk.heading_path.join(" > ")).collect();
        assert_eq!(paths, vec!["Title > A > A.1", "Title > A > A.2", "Title > B"]);
    }

    #[test]
    fn heading_markup_is_cleaned() {
        let chunks = chunk_document(&one_page(vec![heading(2, "**Bold Heading**"), block("text", "x")]));
        assert_eq!(chunks[0].heading_path, vec!["Bold Heading"]);
    }

    #[test]
    fn very_long_paragraph_is_split_at_sentences_within_the_hard_limit() {
        let sentence = "This sentence is exactly seventy characters long, give or take a few. ";
        let long = sentence.repeat(100);
        assert!(long.len() >= 7000);
        let chunks = chunk_document(&one_page(vec![block("text", &long)]));
        assert!(chunks.len() >= 3);
        for chunk in &chunks {
            assert!(chunk.text.chars().count() <= HARD_LIMIT);
            assert!(
                chunk.text.ends_with('.'),
                "split at a sentence boundary: {:?}",
                &chunk.text[chunk.text.len() - 10..]
            );
        }
        let rejoined: Vec<&str> = chunks.iter().flat_map(|chunk| chunk.text.split(". ")).collect();
        assert_eq!(rejoined.len(), 100, "no sentence is cut in the middle");
    }

    #[test]
    fn text_without_sentence_boundaries_splits_at_whitespace_then_characters() {
        let words = "word ".repeat(1500);
        for chunk in chunk_document(&one_page(vec![block("text", &words)])) {
            assert!(chunk.text.chars().count() <= HARD_LIMIT);
            assert!(chunk.text.ends_with("word"), "cut at whitespace");
        }
        let solid = "x".repeat(7000);
        let chunks = chunk_document(&one_page(vec![block("text", &solid)]));
        assert!(chunks.iter().all(|chunk| chunk.text.chars().count() <= HARD_LIMIT));
        assert_eq!(chunks.iter().map(|chunk| chunk.text.len()).sum::<usize>(), 7000);
    }

    #[test]
    fn packs_blocks_up_to_the_soft_limit() {
        let paragraph = "a".repeat(700);
        let chunks = chunk_document(&one_page(vec![block("text", &paragraph); 5]));
        assert_eq!(chunks.len(), 3, "2 + 2 + 1 paragraphs");
        assert!(chunks.iter().all(|chunk| chunk.text.chars().count() <= SOFT_LIMIT));
    }

    #[test]
    fn tables_equations_and_code_stay_whole_up_to_the_hard_limit() {
        let table = format!("<table>{}</table>", "<tr><td>cell</td></tr>".repeat(100));
        assert!(table.len() > SOFT_LIMIT && table.len() < HARD_LIMIT);
        let chunks = chunk_document(&one_page(vec![
            block("text", "intro"),
            block("table", &table),
            block("equation", "x^2"),
            block("code", "fn main() {}"),
        ]));
        assert!(chunks.iter().any(|chunk| chunk.text == table), "oversized-for-soft table is its own whole chunk");
        let huge = block("table", &format!("<table>{}</table>", "<tr><td>cell</td></tr>\n".repeat(400)));
        let chunks = chunk_document(&one_page(vec![huge]));
        assert!(chunks.len() > 1 && chunks.iter().all(|chunk| chunk.text.chars().count() <= HARD_LIMIT));
    }

    #[test]
    fn captions_and_footnotes_are_appended_to_their_block() {
        let mut image = block("image", "");
        image.captions = vec![note("Figure 1: A plot."), note("")];
        image.footnotes = vec![note("Source: lab.")];
        image.image_source = Some("images/a.png".to_owned());
        let mut chart = block("chart", "data");
        chart.image_source = Some("data:image/png;base64,AAAA".to_owned());
        let chunks = chunk_document(&one_page(vec![image, chart]));
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "Figure 1: A plot.\nSource: lab.\n\ndata");
        assert_eq!(chunks[0].images, vec!["images/a.png"], "data URIs are not image entries");
        assert_eq!(chunks[0].block_types, vec!["image", "chart"]);
    }

    fn note(content: &str) -> Note {
        Note {
            content: content.to_owned(),
            bbox: None,
        }
    }

    #[test]
    fn pages_and_boxes_are_one_based_sorted_and_unique() {
        let mut first = block("text", "a");
        first.bbox = Some([0.1, 0.1, 0.9, 0.2]);
        let mut second = block("text", "b");
        second.bbox = Some([0.1, 0.3, 0.9, 0.4]);
        let document = Document {
            producer_version: None,
            pages: vec![
                Page {
                    page_idx: 4,
                    blocks: vec![first.clone(), first],
                },
                Page {
                    page_idx: 5,
                    blocks: vec![second],
                },
            ],
        };
        let chunks = chunk_document(&document);
        assert_eq!(chunks[0].pages, vec![5, 6]);
        assert_eq!(chunks[0].boxes.len(), 2);
        assert_eq!(chunks[0].boxes[0].page, 5);
        assert_eq!(chunks[0].boxes[1].page, 6);
    }

    #[test]
    fn page_markdown_renders_headings_by_level_and_attached_notes() {
        let mut table = block("table", "| a | b |");
        table.captions = vec![Note {
            content: "Table 1".to_owned(),
            bbox: None,
        }];
        let page = one_page(vec![heading(1, "**Title**"), heading(2, "1 Intro"), block("text", "Body."), table]);
        assert_eq!(page_markdown(&page.pages[0]), "# Title\n\n## 1 Intro\n\nBody.\n\n| a | b |\nTable 1");
        assert_eq!(page_markdown(&one_page(Vec::new()).pages[0]), "");
    }

    #[test]
    fn embed_text_omits_empty_parts() {
        let mut chunk =
            chunk_document(&one_page(vec![heading(1, "T"), heading(2, "Methods"), block("text", "body")])).remove(0);
        assert_eq!(embed_text("My Paper", &chunk), "My Paper\nT > Methods\n\nbody");
        assert_eq!(embed_text("", &chunk), "T > Methods\n\nbody");
        chunk.heading_path.clear();
        assert_eq!(embed_text("My Paper", &chunk), "My Paper\n\nbody");
        assert_eq!(embed_text(" ", &chunk), "body");
    }

    #[test]
    fn bibliography_headings_ignore_case_and_numbering() {
        for title in [
            "References",
            "REFERENCES",
            "7. References",
            "7 References",
            "VII. REFERENCES",
            "iv) bibliography",
            "Literature Cited",
            "Works Cited",
            "Literatur",
            "  Références ",
            "10.2 References",
        ] {
            let chunks = chunk_document(&one_page(vec![heading(2, title), block("text", "[1] A. Author.")]));
            assert!(chunks[0].bibliography, "{title}");
        }
        for title in ["Related Work", "Reference Frames", "Civic Literature Review", "Conclusions"] {
            let chunks = chunk_document(&one_page(vec![heading(2, title), block("text", "Body.")]));
            assert!(!chunks[0].bibliography, "{title}");
        }
    }

    #[test]
    fn bibliography_uses_the_nearest_heading_and_ref_text_blocks() {
        let nested = chunk_document(&one_page(vec![
            heading(2, "References"),
            heading(3, "Primary sources"),
            block("text", "[1] Source."),
        ]));
        assert!(!nested[0].bibliography, "nearest heading decides");
        let by_block = chunk_document(&one_page(vec![heading(2, "Notes"), block("ref_text", "[1] Cited work.")]));
        assert!(by_block[0].bibliography);
        let after = chunk_document(&one_page(vec![
            heading(2, "References"),
            block("text", "[1] Cited."),
            heading(2, "Appendix"),
            block("text", "More."),
        ]));
        assert_eq!(after.iter().map(|chunk| chunk.bibliography).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn empty_and_furniture_only_documents_produce_no_chunks() {
        assert!(chunk_document(&one_page(vec![heading(2, "Only a heading"), block("text", "  ")])).is_empty());
    }

    #[test]
    fn chunking_is_deterministic_and_unknown_types_are_text() {
        assert_eq!(fixture_chunks(), fixture_chunks());
        assert!(fixture_chunks().iter().any(|chunk| chunk.block_types.iter().any(|t| t == "pull_quote")));
    }

    #[test]
    fn fixture_zip_round_trips_through_cache_parser_and_chunker() {
        let fixture: &[u8] = include_bytes!("fixtures/structured_content.json");
        let zip = crate::semantic::cache::test_zip(&[
            ("markdown.md", b"# A Study of Things"),
            ("structured_content.json", fixture),
            ("images/page_2_image_0.jpg", b"jpg"),
        ]);
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = crate::semantic::cache::MineruCache::new(temporary.path());
        let key = crate::semantic::cache::CacheKey::derive("ATT12345", Some("abc"), None, "auto");
        cache.publish(&key, &zip).expect("publishes");
        assert!(cache.contains(&key).expect("hit"));
        let structured = crate::semantic::cache::read_structured_content(std::io::Cursor::new(&zip)).expect("reads");
        assert_eq!(chunk_document(&document::parse(&structured).expect("parses")), fixture_chunks());
    }

    #[test]
    fn fixture_chunks_match_reviewed_snapshot() {
        let summary: Vec<_> = fixture_chunks()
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
                    "text": chunk.text.chars().take(80).collect::<String>(),
                })
            })
            .collect();
        insta::assert_snapshot!("fixture-chunks", serde_json::to_string_pretty(&summary).expect("serializes"));
    }
}
