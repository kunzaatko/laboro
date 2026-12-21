//! The chunking of `CHUNKER_VERSION` 7, kept only for `laboro index migrate`, which carries
//! cached enrichment from it to the current chunking. Removed with the command.

use std::collections::BTreeMap;

use super::chunker::{Chunk, ChunkingConfig, Element, MENTIONS, UNIT_SEPARATOR, build_chunks, mention_window};
use super::document::Document;
use super::references::{Defined, Labels, RefKind};
use super::units;

/// Chunks a parsed document the way `CHUNKER_VERSION` 7 did: floats placed in the one chunk that
/// mentions them.
pub(crate) fn chunk_document(document: &Document, config: &ChunkingConfig) -> Vec<Chunk> {
    let document = units::normalize(document, config);
    let labels = Labels::collect(&document);
    let sections = units::build_sections(&document, config);
    let (chunks, floats) = build_chunks(&sections, &labels, config);
    follow_mentions(chunks, &floats, &labels)
}

/// Where each element is mentioned: the prose chunks (not bibliography, not a table or figure)
/// that mention it, and the windows around the mentions, keyed by the element's chunk and index.
fn mention_sites(
    chunks: &[Chunk],
    floats: &[Option<(usize, usize)>],
    labels: &Labels,
) -> BTreeMap<(usize, usize), (Vec<usize>, Vec<String>)> {
    let mut by_label: BTreeMap<Defined, (usize, usize)> = BTreeMap::new();
    for (index, chunk) in chunks.iter().enumerate() {
        for (position, element) in chunk.elements.iter().enumerate() {
            for label in &element.labels {
                by_label.entry((element.kind, label.clone())).or_insert((index, position));
            }
        }
    }
    let mut sites: BTreeMap<(usize, usize), (Vec<usize>, Vec<String>)> = BTreeMap::new();
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.bibliography || floats[index].is_some() {
            continue;
        }
        // Display equations are their own paragraphs; a tag in their LaTeX is no mention.
        for paragraph in chunk.text.split(UNIT_SEPARATOR).filter(|paragraph| !paragraph.starts_with("$$")) {
            for mention in labels.mentions(paragraph) {
                let Some(at) = by_label.get(&mention.defined) else {
                    continue;
                };
                let (mentioning, windows) = sites.entry(*at).or_default();
                if mentioning.last() != Some(&index) {
                    mentioning.push(index);
                }
                let window = mention_window(paragraph, mention.span);
                if windows.len() < MENTIONS && !windows.iter().any(|kept| kept.contains(&window)) {
                    windows.push(window);
                }
            }
        }
    }
    sites
}

/// Sets every element's [`Element::mentions`] and places each figure or table mentioned in exactly
/// one chunk there. The chunk where it stood (a table's pieces too) keeps its text and moves right
/// after that chunk, under its heading path, unless it holds elements placed elsewhere. Chunk and
/// element ordinals then follow the new order.
fn follow_mentions(mut chunks: Vec<Chunk>, floats: &[Option<(usize, usize)>], labels: &Labels) -> Vec<Chunk> {
    let sites = mention_sites(&chunks, floats, labels);
    // The chunk each placed element goes to, and the elements each float chunk sends away.
    let mut placed: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (&(index, position), (mentioning, windows)) in &sites {
        chunks[index].elements[position].mentions.clone_from(windows);
        let floating = floats[index].is_some() && chunks[index].elements[position].kind != RefKind::Equation;
        if let [target] = mentioning.as_slice()
            && floating
            && *target != index
        {
            placed.insert((index, position), *target);
        }
    }
    // A float moves with its elements when they all go to one chunk.
    let mut float_targets: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (index, float) in floats.iter().enumerate() {
        let Some(float) = float else {
            continue;
        };
        let targets: Vec<Option<&usize>> =
            (0..chunks[index].elements.len()).map(|position| placed.get(&(index, position))).collect();
        if let Some(Some(target)) = targets.first()
            && targets.iter().all(|other| *other == Some(*target))
        {
            float_targets.insert(*float, **target);
        }
    }
    let mut incoming: BTreeMap<usize, Vec<Element>> = BTreeMap::new();
    for (index, chunk) in chunks.iter_mut().enumerate() {
        let elements = std::mem::take(&mut chunk.elements);
        for (position, element) in elements.into_iter().enumerate() {
            match placed.get(&(index, position)) {
                Some(target) => incoming.entry(*target).or_default().push(element),
                None => chunk.elements.push(element),
            }
        }
    }
    let moved = |index: usize| floats[index].and_then(|float| float_targets.get(&float).copied());
    let mut order: Vec<usize> = Vec::with_capacity(chunks.len());
    for index in 0..chunks.len() {
        if moved(index).is_none() {
            order.push(index);
            order.extend((0..chunks.len()).filter(|other| moved(*other) == Some(index)));
        }
    }
    for index in 0..chunks.len() {
        if let Some(target) = moved(index) {
            let (heading_path, front_matter) = (chunks[target].heading_path.clone(), chunks[target].front_matter);
            chunks[index].heading_path = heading_path;
            chunks[index].front_matter = front_matter;
        }
    }
    for (target, elements) in incoming {
        chunks[target].elements.extend(elements);
    }
    let mut slots: Vec<Option<Chunk>> = chunks.into_iter().map(Some).collect();
    let mut ordered: Vec<Chunk> = order.into_iter().filter_map(|index| slots[index].take()).collect();
    let mut element_ordinal = 0;
    for (ordinal, chunk) in ordered.iter_mut().enumerate() {
        chunk.ordinal = ordinal;
        for element in &mut chunk.elements {
            element.ordinal = element_ordinal;
            element.chunk_ordinal = ordinal;
            element_ordinal += 1;
        }
    }
    ordered
}
