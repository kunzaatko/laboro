//! MinerU extraction provider (first [`ContentProvider`]).
//!
//! MinerU is treated as an external document-extraction/understanding service
//! behind a Rust integration layer. All MinerU-specific types, the artifact
//! bundle implementation, the native chunker, and the provider-local
//! provenance live here and must NOT leak into other [`crate::semantic`]
//! modules.
//!
//! ## Phase-1 scope
//!
//! This module establishes the provider structure, the concrete
//! [`MineruDocument`] type contract, the [`MineruArtifactBundle`] (an
//! implementation of [`crate::semantic::extraction::ProviderArtifactBundle`]),
//! the [`MineruProvenance`] type, and the native [`MineruChunker`]. Parsing of
//! the provider's `content_list_v2` / `middle.json` outputs through generated
//! Typify types and layout-aware segmentation are Phase-2 bootstrap work
//! (task 2.5).
//!
//! ## Provider isolation
//!
//! No generic [`crate::semantic`] module imports types from this module except
//! the closed [`PersistedProviderProvenance`] union (see
//! [`crate::semantic::provenance`]) which must enumerate built-in providers.
//! Consumers select MinerU via whole-provider-pipeline dispatch, not a
//! compatibility matrix.

#![expect(dead_code, reason = "Phase-2 MinerU provider contract consumed by later phases")]

use std::collections::BTreeMap;

pub(crate) mod generated;
use crate::semantic::chunking::{BBox, Chunk, Chunker, ChunkerIdentity, ConfigHash, Location};
use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::provenance::{
    ChunkProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, ProviderProvenance,
};

/// A concrete MinerU document.
///
/// MinerU owns its concrete document type; the provider chunker consumes it
/// directly without requiring a shared projection (spec: "V1 SHALL NOT require
/// a provider-neutral Document projection"). Parsing `content_list_v2` /
/// `middle.json` into it is Phase-2 bootstrap.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruDocument {
    /// Deterministic identity of the retained source document.
    pub(crate) id: String,
    /// Typed layout elements in reading order (page-aware, bbox-bearing).
    /// Populated by the Phase-2 parser; empty until then.
    pub(crate) elements: Vec<MineruElement>,
    /// Provider backend metadata (schema version, fonts, etc.).
    pub(crate) metadata: BTreeMap<String, serde_json::Value>,
}

/// A single typed MinerU layout element (from `content_list_v2`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruElement {
    /// Semantic type (`text`, `title`, `table`, `figure`, ...).
    pub(crate) kind: String,
    /// Bounding box `[x0, y0, x1, y1]` in provider units.
    pub(crate) bbox: [i32; 4],
    /// Raw element content (typed in Phase 2).
    pub(crate) content: serde_json::Value,
    /// Optional subtype.
    pub(crate) sub_type: Option<String>,
}

impl MineruDocument {
    /// Create a typed MinerU document with the given identity.
    pub(crate) fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            elements: Vec::new(),
            metadata: BTreeMap::new(),
        }
    }

    /// Borrow the document identity.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
}

/// Provider-local provenance for MinerU chunks.
///
/// Supplies the common [`ProviderProvenance`] behavior and the closed persisted
/// union variant during materialization.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruProvenance {
    /// Optional layout-processing detail (e.g. layout version) for diagnostics;
    /// kept provider-local and represented by the `mineru` union variant.
    pub(crate) layout: Option<String>,
}

impl ProviderProvenance for MineruProvenance {
    fn persisted(&self) -> PersistedProviderProvenance {
        PersistedProviderProvenance::Mineru(self.clone())
    }
}

/// MinerU artifact bundle: a lossless multi-artifact container.
///
/// The design treats the ZIP as the canonical cached provider artifact. Phase 1
/// models the bundle as a set of named byte artifacts (the manifest/retrieval
/// contract); ZIP and derived-file retention is Phase-2/3 work. This implements
/// the shared retention trait.
#[derive(Debug, Clone)]
pub(crate) struct MineruArtifactBundle {
    identity: String,
    artifacts: BTreeMap<String, Vec<u8>>,
}

impl MineruArtifactBundle {
    /// Create a bundle with the given identity and named artifacts.
    pub(crate) fn new(identity: impl Into<String>, artifacts: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            identity: identity.into(),
            artifacts,
        }
    }
}

impl ProviderArtifactBundle for MineruArtifactBundle {
    fn identity(&self) -> &str {
        &self.identity
    }

    fn manifest(&self) -> Vec<String> {
        // Return the actual stored artifact names (canonical BTreeMap key
        // order), so cache rehydration sees exactly what the bundle holds.
        self.artifacts.keys().cloned().collect()
    }

    fn artifact(&self, name: &str) -> Option<&[u8]> {
        self.artifacts.get(name).map(|v| v.as_slice())
    }
}

/// The MinerU-native layout-aware chunker.
///
/// A chunker instance is scoped to one extraction run and carries the run's
/// content + extraction provenance so the produced chunks (the unified
/// [`Chunk<MineruProvenance>`] seam) carry the composed
/// [`ChunkProvenance<MineruProvenance>`]; materialization explicitly converts it
/// to the persisted union (task 2.3).
pub(crate) struct MineruChunker {
    identity: ChunkerIdentity,
    content: ContentProvenance,
    extraction: ExtractionProvenance,
}

impl MineruChunker {
    /// Create the built-in MinerU chunker for one extraction run, carrying the
    /// run's content + extraction provenance. The chunker's configuration
    /// identity is the hash of the supplied canonical config bytes (see
    /// [`ConfigHash`]); equal configs hash identically.
    pub(crate) fn new(content: ContentProvenance, extraction: ExtractionProvenance, config: &str) -> Self {
        Self {
            identity: ChunkerIdentity {
                id: "mineru-layout",
                version: 1,
                config_hash: ConfigHash::from_canonical(config.as_bytes()),
            },
            content,
            extraction,
        }
    }
}

impl Chunker for MineruChunker {
    type Input<'a> = &'a MineruDocument;
    type Output = Chunk<MineruProvenance>;

    fn identity(&self) -> ChunkerIdentity {
        self.identity.clone()
    }

    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output> {
        // Phase 1: minimal pass-through of typed elements, deriving a canonical
        // Location (ordinal + bbox enrichment). Layout-aware segmentation is
        // Phase-2 work (task 2.5).
        input
            .elements
            .iter()
            .enumerate()
            .map(|(i, element)| {
                let text = match &element.content {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let ordinal = u32::try_from(i).unwrap_or(u32::MAX);
                let mut location = Location::flat(ordinal);
                location.bbox = Some(BBox::new(element.bbox));
                Chunk {
                    text,
                    location,
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: MineruProvenance {
                            layout: element.kind.clone().into(),
                        },
                    },
                    metadata: None,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::provenance::SourceTier;

    fn run_provenance() -> (ContentProvenance, ExtractionProvenance) {
        (
            ContentProvenance {
                item_key: "ITEM".to_string(),
                attachment_key: Some("ATT".to_string()),
                source_version: Some(1),
                source_tier: SourceTier::RichProvider,
            },
            ExtractionProvenance {
                provider_kind: "mineru".to_string(),
                processing_identity: "mineru@2.6.0".to_string(),
                parser_schema: "content_list_v2/1".to_string(),
            },
        )
    }

    #[test]
    fn mineru_bundle_implements_retention_contract() {
        let mut artifacts = BTreeMap::new();
        artifacts.insert("middle.json".to_string(), b"{}".to_vec());
        let bundle = MineruArtifactBundle::new("ext-1", artifacts);
        assert_eq!(bundle.identity(), "ext-1");
        assert_eq!(bundle.manifest(), vec!["middle.json"]);
        assert_eq!(bundle.artifact("middle.json"), Some(b"{}".as_slice()));
        assert_eq!(bundle.artifact("content_list_v2.json"), None);
    }

    #[test]
    fn mineru_chunker_chunks_native_document_directly() {
        // MineruChunker consumes MineruDocument directly — no shared Document
        // projection involved (spec: rich provider content chunked natively).
        let (content, extraction) = run_provenance();
        let mut doc = MineruDocument::new("doc-1");
        doc.elements.push(MineruElement {
            kind: "text".to_string(),
            bbox: [0, 0, 100, 20],
            content: serde_json::Value::String("hello".to_string()),
            sub_type: None,
        });
        let chunker = MineruChunker::new(content, extraction, "cfg");
        assert_eq!(chunker.identity().id, "mineru-layout");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "hello");
        assert_eq!(chunks[0].provenance.content.item_key, "ITEM");
        assert_eq!(chunks[0].provenance.extraction.provider_kind, "mineru");
    }

    #[test]
    fn mineru_chunk_provenance_converts_to_persisted_union() {
        // Explicit conversion at materialization: ChunkProvenance<MineruProvenance>
        // -> CanonicalProvenance with the tagged Mineru persisted variant.
        let (content, extraction) = run_provenance();
        let mut doc = MineruDocument::new("doc-1");
        doc.elements.push(MineruElement {
            kind: "text".to_string(),
            bbox: [0, 0, 100, 20],
            content: serde_json::Value::String("x".to_string()),
            sub_type: None,
        });
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        let canonical = chunks[0].provenance.clone().into_persisted();
        assert_eq!(canonical.content.item_key, "ITEM");
        assert_eq!(
            canonical.provider,
            PersistedProviderProvenance::Mineru(MineruProvenance {
                layout: Some("text".to_string())
            })
        );
    }
}
