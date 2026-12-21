//! The enrichment prompts of `CHUNKER_VERSION` 7 (context prompt version 2), kept only for
//! `laboro index migrate`, which carries cached answers from them to the current prompts. Removed
//! with the command.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use super::{
    Cached, Element, EnrichmentCache, EnrichmentConfig, Target, block_at, cache_key, image_of, keyed, prompt_head,
    region_prompt, regions, text_window, with_markers,
};
use crate::semantic::mineru::chunker::{Chunk, ChunkingConfig, Paper, chunk_paper};
use crate::semantic::mineru::document::Document;
use crate::semantic::mineru::references::RefKind;

/// The prompt versions of these prompts.
const CONTEXT_PROMPT_VERSION: &str = "2";
const ELEMENT_PROMPT_VERSION: &str = "5";

/// What [`migrate`] found for the current enrichment inputs of one paper.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Migrated {
    /// Answers copied from the old inputs.
    pub(crate) copied: usize,
    /// Inputs already answered.
    pub(crate) present: usize,
    /// Inputs with no answer under either.
    pub(crate) missing: usize,
}

impl Migrated {
    pub(crate) fn add(&mut self, other: Self) {
        self.copied += other.copied;
        self.present += other.present;
        self.missing += other.missing;
    }
}

/// Copies the cached answers of one paper chunked as `CHUNKER_VERSION` 7 did to the keys of its
/// current enrichment inputs: element descriptions to the same element (its block and content),
/// a region's context note from the old chunk holding the region's middle character, marked
/// `migrated`. Existing answers are kept; nothing is written when `dry_run`. Blocking file I/O.
pub(crate) fn migrate(
    config: &EnrichmentConfig,
    cache_dir: &Path,
    title: &str,
    document: &Document,
    chunking: &ChunkingConfig,
    images: &BTreeMap<String, Vec<u8>>,
    dry_run: bool,
) -> std::io::Result<Migrated> {
    let cache = EnrichmentCache::new(cache_dir);
    let old = crate::semantic::mineru::legacy::chunk_document(document, chunking);
    let Paper {
        chunks,
        sections,
    } = chunk_paper(document, chunking);
    // (new key, old key if any, whether the copy is a migrated context note)
    let mut pairs: Vec<(String, Option<String>, bool)> = Vec::new();
    if let Some(target) = config.targets.get(&Target::Context) {
        for region in regions(&chunks, &sections, target.region_chars) {
            let input = region_prompt(title, &sections, &region, target.window_chars);
            let section = &sections[region.section];
            let blocks: Vec<&str> =
                section.blocks[region.blocks.clone()].iter().map(|block| block.text.as_str()).collect();
            let separator = crate::semantic::mineru::chunker::UNIT_SEPARATOR.chars().count();
            let middle = blocks.iter().map(|text| text.chars().count() + separator).sum::<usize>() / 2;
            let id = section.blocks[region.blocks.start + block_at(&blocks, middle).0].id;
            let holder = old.iter().position(|chunk| chunk.units.iter().any(|unit| unit.origin == id));
            let from = holder.map(|index| {
                let input = context_prompt(title, &old, index, target.window_chars);
                keyed(Target::Context, CONTEXT_PROMPT_VERSION, target, &input, None)
            });
            pairs.push((cache_key(Target::Context, target, &input, None), from, true));
        }
    }
    for (index, chunk) in chunks.iter().enumerate().filter(|(_, chunk)| !chunk.bibliography) {
        for (position, element) in chunk.elements.iter().enumerate() {
            let kind = Target::of(element.kind);
            let Some(target) = config.targets.get(&kind) else {
                continue;
            };
            let image = target.sends_images(kind).then(|| image_of(element, images)).flatten();
            let input =
                super::element_prompt(title, &chunks, &sections, index, position, target.window_chars, image.is_some());
            let from = old.iter().enumerate().filter(|(_, chunk)| !chunk.bibliography).find_map(|(at, chunk)| {
                let same = chunk.elements.iter().position(|other| {
                    other.kind == element.kind && other.block == element.block && other.content == element.content
                })?;
                let input = element_prompt(title, &old, at, same, target.window_chars, image.is_some());
                Some(keyed(kind, ELEMENT_PROMPT_VERSION, target, &input, image.as_ref()))
            });
            pairs.push((cache_key(kind, target, &input, image.as_ref()), from, false));
        }
    }
    let mut migrated = Migrated::default();
    for (key, from, context) in pairs {
        if cache.read(&key).is_some() {
            migrated.present += 1;
        } else if let Some(cached) = from.and_then(|from| cache.read(&from)) {
            if !dry_run {
                let copy = Cached {
                    migrated: context,
                    ..cached
                };
                let body = serde_json::to_string(&copy).map_err(std::io::Error::other)?;
                cache.write(&key, body.as_bytes())?;
            }
            migrated.copied += 1;
        } else {
            migrated.missing += 1;
        }
    }
    Ok(migrated)
}

/// The text of chunk `index`'s section (the contiguous chunks sharing its heading path), each chunk
/// as `text` gives it, at most `window_chars` characters around `focus` (a chunk and a byte of its
/// text; the middle of chunk `index` when `None`) when the section is longer. The window is cut
/// between paragraphs, and inside the paragraph at the focus only between lines (table rows) or
/// sentences, so it never ends inside a row or a sentence; only a single line or sentence longer
/// than the window is cut at words.
fn section_window<'a>(
    chunks: &'a [Chunk],
    index: usize,
    window_chars: usize,
    focus: Option<(usize, usize)>,
    text: &dyn Fn(usize) -> Cow<'a, str>,
) -> String {
    let section = section_of(chunks, index);
    let (first, last) = (*section.start(), *section.end());
    let (focus_chunk, focus_byte) = focus.unwrap_or_else(|| {
        let own = text(index);
        let middle = own.chars().count() / 2;
        (index, own.char_indices().nth(middle).map_or(own.len(), |(byte, _)| byte))
    });
    let texts: Vec<Cow<'a, str>> = (first..=last).map(text).collect();
    text_window(&texts, (focus_chunk - first, focus_byte), window_chars)
}

/// The chunks of chunk `index`'s section: the contiguous chunks sharing its heading path.
fn section_of(chunks: &[Chunk], index: usize) -> std::ops::RangeInclusive<usize> {
    let path = &chunks[index].heading_path;
    let mut first = index;
    while first > 0 && chunks[first - 1].heading_path == *path {
        first -= 1;
    }
    let mut last = index;
    while last + 1 < chunks.len() && chunks[last + 1].heading_path == *path {
        last += 1;
    }
    first..=last
}

/// The user message for the context note of chunk `index`. It is also the cache input, so it
/// contains everything the output depends on.
fn context_prompt(title: &str, chunks: &[Chunk], index: usize, window_chars: usize) -> String {
    let chunk = &chunks[index];
    let mut prompt = prompt_head(title, &chunk.heading_path);
    let window = section_window(chunks, index, window_chars, None, &|other| Cow::Borrowed(&chunks[other].text));
    prompt.push_str(&format!("\n<section>\n{window}\n</section>\n"));
    prompt.push_str(&format!("\n<passage>\n{}\n</passage>\n\n", chunk.text));
    prompt.push_str(
        "Write one or two plain sentences that situate the passage within the document, so that a search for \
         its topic finds it. Do not restate the passage.",
    );
    prompt
}

fn element_prompt(
    title: &str,
    chunks: &[Chunk],
    index: usize,
    element: usize,
    window_chars: usize,
    image: bool,
) -> String {
    let chunk = &chunks[index];
    let Some(element) = chunk.elements.get(element) else {
        return String::new();
    };
    // The section with the element as a marker, centred on it: the element follows in full.
    // The figures and tables of the section stand in its chunks: their own, or the chunks that
    // followed them to the chunk mentioning them.
    let section = section_of(chunks, index);
    let floats: Vec<&Element> = chunks[section.clone()]
        .iter()
        .flat_map(|other| &other.elements)
        .filter(|other| other.kind != RefKind::Equation)
        .collect();
    let marked: Vec<(String, Option<usize>)> =
        chunks[section.clone()].iter().map(|other| with_markers(&other.text, &floats, element)).collect();
    let first = *section.start();
    let focus = marked.iter().enumerate().find_map(|(offset, (_, own))| Some((first + offset, (*own)?)));
    let text = |other: usize| {
        Cow::Owned(
            other
                .checked_sub(first)
                .and_then(|offset| marked.get(offset))
                .map(|(text, _)| text.clone())
                .unwrap_or_default(),
        )
    };
    let window = section_window(chunks, index, window_chars, focus, &text);
    super::element_prompt_body(prompt_head(title, &chunk.heading_path), element, &window, image)
}

#[cfg(test)]
mod tests {
    use httpmock::MockServer;

    use super::*;
    use crate::semantic::enrich::tests::config;
    use crate::semantic::usage::EnrichmentUsage;

    #[test]
    fn answers_to_the_old_inputs_are_copied_once_and_context_notes_marked() {
        let server = MockServer::start();
        let config = config(&server, &[Target::Context, Target::Equations, Target::Figures, Target::Tables]);
        let parsed = crate::semantic::mineru::document::parse(include_bytes!(
            "../mineru/fixtures/event_collapse_structured_content.json"
        ))
        .expect("parses");
        let chunking = ChunkingConfig::default();
        let dir = tempfile::tempdir().expect("dir");
        let cache = EnrichmentCache::new(dir.path());
        // Every input of the old chunking answered, as a sync before this version left them.
        let old = crate::semantic::mineru::legacy::chunk_document(&parsed, &chunking);
        let answer = |output: String| {
            serde_json::to_string(&Cached {
                output,
                usage: EnrichmentUsage::default(),
                cut: false,
                migrated: false,
            })
            .expect("serializes")
        };
        for (index, chunk) in old.iter().enumerate().filter(|(_, chunk)| !chunk.bibliography) {
            if !chunk.front_matter {
                let target = &config.targets[&Target::Context];
                let input = context_prompt("Paper", &old, index, target.window_chars);
                let key = keyed(Target::Context, CONTEXT_PROMPT_VERSION, target, &input, None);
                cache.write(&key, answer(format!("note {index}")).as_bytes()).expect("writes");
            }
            for (position, element) in chunk.elements.iter().enumerate() {
                let kind = Target::of(element.kind);
                let target = &config.targets[&kind];
                let input = element_prompt("Paper", &old, index, position, target.window_chars, false);
                let key = keyed(kind, ELEMENT_PROMPT_VERSION, target, &input, None);
                cache.write(&key, answer(format!("description {index}.{position}")).as_bytes()).expect("writes");
            }
        }
        let run = |dry_run| {
            migrate(&config, dir.path(), "Paper", &parsed, &chunking, &BTreeMap::new(), dry_run).expect("migrates")
        };
        let planned = run(true);
        assert!(planned.copied > 10 && planned.present == 0 && planned.missing == 0, "{planned:?}");
        assert_eq!(run(true), planned, "a dry run writes nothing");
        assert_eq!(run(false), planned);
        let total = planned.copied;
        assert_eq!(
            run(false),
            Migrated {
                copied: 0,
                present: total,
                missing: 0
            },
            "once"
        );

        let Paper {
            chunks,
            sections,
        } = chunk_paper(&parsed, &chunking);
        let target = &config.targets[&Target::Context];
        let region = &regions(&chunks, &sections, target.region_chars)[0];
        let key = cache_key(Target::Context, target, &region_prompt("Paper", &sections, region, 6000), None);
        let note = cache.read(&key).expect("copied");
        assert!(note.migrated && note.output.starts_with("note "), "{note:?}");
    }
}
