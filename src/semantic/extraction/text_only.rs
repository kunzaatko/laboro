//! Text-only content contracts for Zotero full text.
//!
//! This module owns a concrete plain-text content model ([`TextOnlyDocument`],
//! wrapping Zotero full-text), a deterministic native chunker
//! ([`TextOnlyChunker`]) emitting provider-owned [`TextOnlyChunk`]s, and
//! provider-local provenance ([`TextOnlyProvenance`]).
//!
//! Status: V1 runs MinerU as its only extraction provider (no fallback);
//! these contracts are RETAINED for the planned Zotero-Full-Text source mode
//! (task 3.1's source-priority work) and are not wired into any runtime
//! pipeline yet. Its point-identity/payload materialization is likewise
//! deferred: `ProviderId` is fixed to exactly `Mineru` by
//! `provider-pipeline-selection`, so a text-only variant needs an explicit
//! OpenSpec decision first.
//!
//! Text-only chunks leave layout enrichment absent — only deterministic
//! ordinal + character-range grounding is produced ("Canonical locations
//! SHALL support flat and layout-aware content"), so a future flat `chunk`
//! payload would carry `content` and `ordinal` only.

use crate::semantic::chunking::{Chunker, ChunkerIdentity, ConfigHash, TextRange};
use crate::semantic::provenance::{ChunkProvenance, ContentProvenance, ExtractionProvenance, ProviderProvenance};

/// A concrete plain-text content model owned by the text-only provider.
///
/// Wraps Zotero full-text content plus a stable document identity. There is no
/// shared provider-neutral `Document`; the text-only provider chunks its own
/// type directly.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct TextOnlyDocument {
    /// Stable identity of the retained source content.
    pub(crate) id: String,
    /// Normalized plain-text content (Zotero full text).
    pub(crate) text: String,
}

impl TextOnlyDocument {
    /// Create a text-only document with the given identity and plain text.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }
}

/// Provider-local provenance for text-only chunks.
///
/// Text-only content is normalized plain text; there is little provider-specific
/// shape, so this is a minimal marker that still satisfies the closed persisted
/// union.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TextOnlyProvenance {
    /// The content form this record came from (e.g. `"fulltext"`).
    pub(crate) content_form: Option<String>,
}

impl ProviderProvenance for TextOnlyProvenance {
    fn persisted(&self) -> crate::semantic::provenance::PersistedProviderProvenance {
        crate::semantic::provenance::PersistedProviderProvenance::TextOnly(self.clone())
    }
}

/// One specialized chunk emitted by the text-only chunker: a paragraph's
/// text, its deterministic ordinal, and its optional character range in the
/// source text (absent when a position exceeds the range type's width).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct TextOnlyChunk {
    /// Deterministic zero-based output ordinal within one chunker run — the
    /// future point-identity discriminator.
    pub(crate) ordinal: usize,
    /// The paragraph's optional character range `[start, end)` in the source
    /// text.
    pub(crate) range: Option<TextRange>,
    /// The paragraph's text.
    pub(crate) text: String,
    /// Typed provider-local provenance (processing/ledger side).
    pub(crate) provenance: ChunkProvenance<TextOnlyProvenance>,
}

/// Deterministic native chunker for Zotero full text.
///
/// Splits the normalized plain text at blank-line paragraph boundaries,
/// emitting one [`TextOnlyChunk`] per paragraph with the paragraph ordinal and
/// its character range `[start, end)`. Boundaries are computed from the text
/// alone, so equal input produces identical chunks and ordinals (idempotent
/// reindexing reuses point identities).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct TextOnlyChunker {
    identity: ChunkerIdentity,
    content: ContentProvenance,
    extraction: ExtractionProvenance,
}

impl TextOnlyChunker {
    /// Create a text-only chunker with the given composed provenance and a
    /// configuration string (the config identity is hashed into the identity).
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(content: ContentProvenance, extraction: ExtractionProvenance, config: &str) -> Self {
        Self {
            identity: ChunkerIdentity {
                id: "text-only",
                version: 1,
                config_hash: ConfigHash::from_canonical(config.as_bytes()),
            },
            content,
            extraction,
        }
    }
}

impl Chunker for TextOnlyChunker {
    type Input<'a> = &'a TextOnlyDocument;
    type Output = TextOnlyChunk;

    fn identity(&self) -> ChunkerIdentity {
        self.identity.clone()
    }

    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output> {
        // Split on blank-line paragraph boundaries, tracking absolute offsets.
        let mut chunks = Vec::new();
        let mut ordinal = 0usize;
        let mut start = 0usize;
        let bytes = input.text.as_bytes();
        let mut i = 0usize;
        let n = bytes.len();
        // Paragraph boundaries are `\n\n` (a blank line). Iterate the text
        // emitting non-empty paragraphs in order.
        while i < n {
            // Find the next blank-line boundary.
            let next = find_paragraph_end(bytes, i);
            let para = &input.text[start.min(n)..next];
            if !para.trim().is_empty() {
                // The character range is optional enrichment measured in
                // CHARACTERS (the TextRange contract), so the paragraph's
                // byte boundaries are converted to character offsets;
                // positions that exceed the range type's width leave the
                // range absent rather than truncating.
                let char_start = input.text[..start].chars().count();
                let char_end = input.text[..next].chars().count();
                let range = match (u32::try_from(char_start), u32::try_from(char_end)) {
                    (Ok(range_start), Ok(range_end)) => TextRange::try_new(range_start, range_end).ok(),
                    _ => None,
                };
                chunks.push(TextOnlyChunk {
                    ordinal,
                    range,
                    text: para.to_string(),
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: TextOnlyProvenance {
                            content_form: Some("fulltext".to_string()),
                        },
                    },
                });
                ordinal += 1;
            }
            if next >= n {
                break;
            }
            // Skip the boundary separators and continue from the next non-blank.
            i = next;
            // Advance past consecutive blank lines.
            while i < n && is_blank_line(&bytes[i..]) {
                i = next_byte_line(bytes, i);
            }
            start = i;
        }
        chunks
    }
}

/// Find the end index of the paragraph starting at `start` (exclusive) — the
/// first blank-line boundary, or `n` if none.
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn find_paragraph_end(bytes: &[u8], start: usize) -> usize {
    let n = bytes.len();
    let mut i = start;
    while i < n {
        if bytes.get(i..i + 2) == Some(b"\n\n") {
            return i;
        }
        i += 1;
    }
    n
}

/// Returns true if the slice at `i` is a blank line (only whitespace until `\n`).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn is_blank_line(bytes: &[u8]) -> bool {
    for &b in bytes {
        if b == b'\n' {
            return true;
        }
        if !b.is_ascii_whitespace() {
            return false;
        }
    }
    true
}

/// Return the index just past the next `\n` (or the slice end).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn next_byte_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::provenance::SourceTier;

    fn run_provenance() -> (ContentProvenance, ExtractionProvenance) {
        (
            ContentProvenance {
                item_key: "ITEM".to_string(),
                attachment_key: Some("ATTACH01".to_string()),
                source_version: Some(1),
                source_tier: SourceTier::ZoteroFullText,
            },
            ExtractionProvenance {
                provider_kind: "text_only".to_string(),
                processing_identity: "text_only/fulltext/1".to_string(),
                parser_schema: "plain/1".to_string(),
            },
        )
    }

    #[test]
    fn chunks_paragraphs_with_ordinal_and_range() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "first\nparagraph\n\nsecond paragraph");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "first\nparagraph");
        assert_eq!(chunks[1].text, "second paragraph");
        assert_eq!(chunks[0].ordinal, 0);
        assert_eq!(chunks[1].ordinal, 1);
        let range0 = chunks[0].range.expect("small text always has a range");
        assert_eq!((range0.start(), range0.end()), (0, 15));
        assert_eq!(chunks[0].provenance.content.item_key, "ITEM");
        assert_eq!(chunks[0].provenance.provider.content_form.as_deref(), Some("fulltext"));
    }

    #[test]
    fn chunks_are_deterministic_across_equal_input() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "alpha\n\nbeta");
        let chunker = TextOnlyChunker::new(content.clone(), extraction.clone(), "cfg");
        let again = TextOnlyChunker::new(content, extraction, "cfg");
        assert_eq!(chunker.chunk(&doc), again.chunk(&doc));
    }

    #[test]
    fn chunk_ranges_are_character_offsets_not_byte_offsets() {
        let (content, extraction) = run_provenance();
        // A multi-byte character before the second paragraph shifts its BYTE
        // start by 4 but its CHARACTER start by 3 — the range contract is
        // characters.
        let doc = TextOnlyDocument::new("doc-1", "é\n\nsecond paragraph");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        let range = chunks[1].range.expect("range");
        assert_eq!((range.start(), range.end()), (3, 19), "character offsets, not bytes");
    }

    #[test]
    fn persisted_provenance_round_trips_text_only() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "hello");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let chunk = &chunker.chunk(&doc)[0];
        let canonical = chunk.provenance.clone().into_persisted();
        let json = serde_json::to_string(&canonical).unwrap();
        let back: crate::semantic::provenance::CanonicalProvenance = serde_json::from_str(&json).unwrap();
        assert_eq!(back, canonical);
        assert!(matches!(back.provider, crate::semantic::provenance::PersistedProviderProvenance::TextOnly(_)));
    }
}
