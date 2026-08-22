//! Text-only content provider for Zotero full text (task 2.6).
//!
//! This provider owns a concrete plain-text content model ([`TextOnlyDocument`],
//! wrapping Zotero full-text), a deterministic native chunker
//! ([`TextOnlyChunker`]), provider-local provenance ([`TextOnlyProvenance`]),
//! and a plain-text renderer. It is the second built-in ContentProvider; it
//! participates in the source-priority fallback chain (task 3.1) when rich
//! ContentProvider extraction is unavailable.
//!
//! Text-only chunks leave layout enrichment (`page`/`bbox`/`path`/`node_ref`)
//! absent in their [`Location`] — only deterministic ordinal + character-range
//! grounding is produced (`"Canonical locations SHALL support flat and
//! layout-aware content"`).

#![expect(dead_code, reason = "Phase-3 text-only provider consumed by source-priority pipeline code")]

use crate::semantic::chunking::{Chunk, Chunker, ChunkerIdentity, ConfigHash, Location, Ordinal, TextRange};
use crate::semantic::provenance::{ChunkProvenance, ContentProvenance, ExtractionProvenance, ProviderProvenance};

/// A concrete plain-text content model owned by the text-only provider.
///
/// Wraps Zotero full-text content plus a stable document identity. There is no
/// shared provider-neutral `Document`; the text-only provider chunks this own
/// type directly.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TextOnlyDocument {
    /// Stable identity of the retained source content.
    pub(crate) id: String,
    /// Normalized plain-text content (Zotero full text).
    pub(crate) text: String,
}

impl TextOnlyDocument {
    /// Create a text-only document with the given identity and plain text.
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

/// Deterministic native chunker for Zotero full text.
///
/// Splits the normalized plain text at blank-line paragraph boundaries, emitting
/// one [`Chunk`] per paragraph with a flat [`Location`] carrying the paragraph
/// ordinal and its character range `[start, end)`. Boundaries are computed from
/// the text alone, so equal input produces identical chunks and derived chunk
/// identities (idempotent reindexing reuses point IDs).
pub(crate) struct TextOnlyChunker {
    identity: ChunkerIdentity,
    content: ContentProvenance,
    extraction: ExtractionProvenance,
}

impl TextOnlyChunker {
    /// Create a text-only chunker with the given composed provenance and a
    /// configuration string (the config identity is hashed into the identity).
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
    type Output = Chunk<TextOnlyProvenance>;

    fn identity(&self) -> ChunkerIdentity {
        self.identity.clone()
    }

    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output> {
        // Split on blank-line paragraph boundaries, tracking absolute offsets.
        let mut chunks = Vec::new();
        let mut ordinal = 0u32;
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
                chunks.push(Chunk {
                    text: para.to_string(),
                    location: Location {
                        ordinal: Ordinal::new(ordinal),
                        range: TextRange::try_new(start as u32, next as u32).ok(),
                        page: None,
                        bbox: None,
                        path: None,
                        node_ref: None,
                    },
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: TextOnlyProvenance {
                            content_form: Some("fulltext".to_string()),
                        },
                    },
                    metadata: None,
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
    use crate::semantic::chunking::{ChunkIdInputs, Chunker, derive_chunk_id};
    use crate::semantic::provenance::SourceTier;

    fn run_provenance() -> (ContentProvenance, ExtractionProvenance) {
        (
            ContentProvenance {
                item_key: "ITEM".to_string(),
                attachment_key: Some("ATT".to_string()),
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
    fn chunks_paragraphs_with_flat_locations() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "first\nparagraph\n\nsecond paragraph");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].text, "first\nparagraph");
        assert_eq!(chunks[1].text, "second paragraph");
        // Text-only locations are flat: ordinal + range, no layout.
        assert_eq!(chunks[0].location.ordinal.value(), 0);
        assert!(chunks[0].location.page.is_none() && chunks[0].location.bbox.is_none());
        let range0 = chunks[0].location.range.unwrap();
        assert_eq!((range0.start(), range0.end()), (0, 15));
        assert_eq!(chunks[0].provenance.content.item_key, "ITEM");
        assert_eq!(chunks[0].provenance.provider.content_form.as_deref(), Some("fulltext"));
    }

    #[test]
    fn chunk_identity_is_stable_and_provider_distinct() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "alpha\n\nbeta");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let identity = chunker.identity();
        let chunks = chunker.chunk(&doc);
        let id_a = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "doc-1",
            chunker_identity: &identity,
            location: &chunks[0].location,
            normalized_text: &chunks[0].text,
        })
        .unwrap();
        let id_b = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "doc-1",
            chunker_identity: &identity,
            location: &chunks[0].location,
            normalized_text: &chunks[0].text,
        })
        .unwrap();
        assert_eq!(id_a, id_b, "equal text-only input must yield stable chunk identity");
        // Distinct provider identity (text-only vs mineru) -> distinct chunk id.
        let mineru_identity = crate::semantic::chunking::ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let id_provider = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "doc-1",
            chunker_identity: &mineru_identity,
            location: &chunks[0].location,
            normalized_text: &chunks[0].text,
        })
        .unwrap();
        assert_ne!(id_a, id_provider, "different providers must yield distinct chunk identities");
    }

    #[test]
    fn persisted_provenance_round_trips_text_only() {
        let (content, extraction) = run_provenance();
        let doc = TextOnlyDocument::new("doc-1", "hello");
        let chunker = TextOnlyChunker::new(content, extraction, "cfg");
        let chunk = &chunker.chunk(&doc)[0].clone();
        let canonical = chunk.provenance.clone().into_persisted();
        let json = serde_json::to_string(&canonical).unwrap();
        let back: crate::semantic::provenance::CanonicalProvenance = serde_json::from_str(&json).unwrap();
        assert_eq!(back, canonical);
        assert!(matches!(back.provider, crate::semantic::provenance::PersistedProviderProvenance::TextOnly(_)));
    }
}
