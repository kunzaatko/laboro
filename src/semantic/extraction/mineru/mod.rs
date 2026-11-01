//! MinerU extraction provider (first ContentProvider).
//!
//! MinerU is treated as an external document-extraction/understanding service
//! behind a Rust integration layer: a local `uvx` CLI invocation (bundle-first,
//! task group 5). All MinerU-specific types, the artifact bundle, the native
//! chunker, typed provenance, and the [`cli`] bundle-first backend live here and
//! must NOT leak into other [`crate::semantic`] modules.
//!
//! ## Structure
//!
//! - [`generated`] — Typify-generated Rust types from version-controlled JSON
//!   Schemas (task 1.3).
//! - [`elements`] — the [`MineruElement`] element seam (kind/bbox/text) over the
//!   generated discriminated element enum.
//! - [`MineruDocument`] — the concrete provider document, derived deterministically
//!   from the retained `content_list_v2` bundle artifact (task 5.6).
//! - [`MineruChunker`] — the provider-native chunker over [`MineruDocument`],
//!   producing the unified [`Chunk<MineruProvenance>`] seam.
//! - [`MineruProvenance`] — provider-local typed provenance.
//! - [`MineruArtifactBundle`] — the retention/retrieval artifact bundle.
//! - [`cli`] — the bundle-first [`ExtractionBackend`] that invokes the pinned
//!   `uvx --from mineru[all]==<version> mineru` CLI for one source (tasks 5.2–5.5).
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

mod cli;
mod elements;
mod generated;

use crate::semantic::chunking::{BBox, Chunk, Chunker, ChunkerIdentity, ConfigHash, Location};
use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::provenance::{
    ChunkProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, ProviderProvenance,
};

use generated::ContentListV2SchemaElement as Element;

/// A concrete MinerU document.
///
/// MinerU owns its concrete document type; the provider chunker consumes it
/// directly without requiring a shared projection (spec: "V1 SHALL NOT require a
/// provider-neutral Document projection"). Built from the Typify-generated,
/// discriminated `Element` (a `oneOf` union over per-type variants) parsed
/// from `content_list_v2` (task 1.3d / 2.5).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruDocument {
    /// Deterministic identity of the retained source document.
    pub(crate) id: String,
    /// Typed layout elements in reading order (page-aware, bbox-bearing),
    /// parsed from `content_list_v2`.
    pub(crate) elements: Vec<Element>,
    /// Provider backend metadata (schema version, fonts, etc.).
    pub(crate) metadata: BTreeMap<String, serde_json::Value>,
}

impl MineruDocument {
    /// Borrow the document identity.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Build a document from a `content_list_v2` payload (pages of elements).
    ///
    /// `content_list_v2` is an array of pages, each an array of `Element`s
    /// in reading order; the document flattens them into a single ordered element
    /// list while retaining the page grouping boundary is unnecessary for the
    /// chunker (each element carries its own layout).
    pub(crate) fn from_content_list(id: impl Into<String>, pages: Vec<Vec<Element>>) -> Self {
        let mut elements = Vec::new();
        for page in pages {
            elements.extend(page);
        }
        Self {
            id: id.into(),
            elements,
            metadata: BTreeMap::new(),
        }
    }

    /// Derive a [`MineruDocument`] from a retained bundle's `content_list_v2`
    /// artifact (task 5.6), without invoking an extractor.
    ///
    /// Reads the single unambiguous `content_list_v2` artifact from the bundle,
    /// parses its page-array JSON into the generated discriminated element type,
    /// and reconstructs the document deterministically. This is what lets a
    /// cached bundle rehydrate a `MineruDocument` without rerunning MinerU
    /// (spec: "A cached bundle is reused → the provider derives the same
    /// supported concrete document without contacting the extraction backend again").
    pub(crate) fn from_bundle(id: impl Into<String>, bundle: &MineruArtifactBundle) -> Result<Self, MineruParseError> {
        let artifact = bundle.content_list_v2_artifact().ok_or(MineruParseError::MissingContentListV2)?;
        let pages: Vec<Vec<Element>> =
            serde_json::from_slice(artifact).map_err(|e| MineruParseError::ContentListV2(e.to_string()))?;
        Ok(Self::from_content_list(id, pages))
    }
}

/// A failure while deriving a [`MineruDocument`] from a retained bundle's
/// `content_list_v2` artifact (task 5.6).
#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruParseError {
    /// The bundle held no unambiguous `content_list_v2` artifact.
    #[error("bundle has no unambiguous `content_list_v2` artifact")]
    MissingContentListV2,
    /// The `content_list_v2` artifact could not be parsed into supported elements.
    #[error("failed to parse `content_list_v2` artifact: {0}")]
    ContentListV2(String),
    /// The bundle held no Markdown artifact.
    #[error("bundle has no Markdown artifact")]
    MissingMarkdown,
    /// The bundle held more than one Markdown artifact.
    #[error("bundle has ambiguous Markdown artifacts: {0}")]
    AmbiguousMarkdown(String),
    /// The bundle held more than one `content_list_v2` artifact.
    #[error("bundle has ambiguous `content_list_v2` artifacts: {0}")]
    AmbiguousContentListV2(String),
    /// The Markdown artifact was not valid UTF-8.
    #[error("bundle Markdown artifact is not valid UTF-8: {0}")]
    InvalidMarkdownUtf8(String),
}

/// Validates a raw named-artifact map as a canonical MinerU bundle
/// (`ocr-cache-key-invalidation`: "Provider parsing SHALL validate reusable
/// artifact bundles").
///
/// A bundle is valid only when it contains exactly one Markdown artifact
/// (basename ending exactly `.md`) and exactly one `content_list_v2` artifact
/// (basename ending exactly `_content_list_v2.json`), the Markdown decodes as
/// UTF-8, and the structured artifact parses into the generated
/// discriminated element shape. Extraction collection, cache publication,
/// and cache reuse all call this so every path applies the same rule.
pub(crate) fn validate_bundle_artifacts(artifacts: &BTreeMap<String, Vec<u8>>) -> Result<(), MineruParseError> {
    let markdown: Vec<&String> = artifacts.keys().filter(|n| n.ends_with(".md")).collect();
    let markdown_bytes = match markdown.as_slice() {
        [] => return Err(MineruParseError::MissingMarkdown),
        [one] => artifacts.get(*one).map(|v| v.as_slice()).unwrap_or_default(),
        many => {
            return Err(MineruParseError::AmbiguousMarkdown(
                many.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            ));
        }
    };
    std::str::from_utf8(markdown_bytes).map_err(|e| MineruParseError::InvalidMarkdownUtf8(e.to_string()))?;

    let structured: Vec<&String> = artifacts.keys().filter(|n| n.ends_with("_content_list_v2.json")).collect();
    let structured_bytes = match structured.as_slice() {
        [] => return Err(MineruParseError::MissingContentListV2),
        [one] => artifacts.get(*one).map(|v| v.as_slice()).unwrap_or_default(),
        many => {
            return Err(MineruParseError::AmbiguousContentListV2(
                many.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            ));
        }
    };
    let _pages: Vec<Vec<Element>> =
        serde_json::from_slice(structured_bytes).map_err(|e| MineruParseError::ContentListV2(e.to_string()))?;
    Ok(())
}

/// Provider-local provenance for MinerU chunks.
///
/// Supplies the common [`ProviderProvenance`] behavior and the closed persisted
/// union variant during materialization.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruProvenance {
    /// The element's semantic kind (e.g. `"paragraph"`, `"table"`), retained as
    /// provider-local provenance for filtering/invalidation.
    pub(crate) kind: Option<String>,
}

impl ProviderProvenance for MineruProvenance {
    fn persisted(&self) -> PersistedProviderProvenance {
        PersistedProviderProvenance::Mineru(self.clone())
    }
}

/// MinerU artifact bundle: a lossless multi-artifact container.
///
/// The design treats the ZIP as the canonical cached provider artifact. Phase 2
/// models the bundle as a set of named byte artifacts (the manifest/retrieval
/// contract); ZIP serialization is Phase-3 work. This implements the shared
/// retention trait.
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

    /// Adopt a new identity (e.g. the extraction processing identity) while
    /// preserving the retained artifacts.
    pub(crate) fn with_identity(mut self, identity: impl Into<String>) -> Self {
        self.identity = identity.into();
        self
    }

    /// All `content_list_v2` artifact names in this bundle, in canonical order.
    ///
    /// MinerU names the structured output `<stem>_content_list_v2.json`; the
    /// predicate matches any name whose basename ends exactly in
    /// `_content_list_v2.json` (case-sensitive, nested paths eligible).
    pub(crate) fn content_list_v2_names(&self) -> Vec<String> {
        self.artifacts.keys().filter(|n| n.ends_with("_content_list_v2.json")).cloned().collect()
    }

    /// The single unambiguous `content_list_v2` artifact, if exactly one exists.
    pub(crate) fn content_list_v2_artifact(&self) -> Option<&[u8]> {
        let names = self.content_list_v2_names();
        if names.len() != 1 {
            return None;
        }
        self.artifact(&names[0])
    }

    /// All Markdown artifact names in this bundle, in canonical order.
    pub(crate) fn markdown_names(&self) -> Vec<String> {
        self.artifacts.keys().filter(|n| n.ends_with(".md")).cloned().collect()
    }

    /// The single unambiguous Markdown artifact, if exactly one exists.
    pub(crate) fn markdown_artifact(&self) -> Option<&[u8]> {
        let names = self.markdown_names();
        if names.len() != 1 {
            return None;
        }
        self.artifact(&names[0])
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

/// Provider-owned rehydrator reconstructing a [`MineruArtifactBundle`] from
/// stored raw named artifacts (task 2.4 storage dispatch). Registered with the
/// storage route table so generic storage never sees MinerU internals.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MineruRehydrator;

impl MineruRehydrator {
    /// Rehydrate the bundle and derive its [`MineruDocument`] in one step —
    /// the cached-reuse path: no extractor is contacted (task 5.6).
    pub(crate) fn rehydrate_document(
        &self,
        id: impl Into<String>,
        artifacts: BTreeMap<String, Vec<u8>>,
    ) -> crate::semantic::storage::RouteResult<MineruDocument> {
        let id = id.into();
        let bundle = MineruArtifactBundle::new(id.clone(), artifacts);
        MineruDocument::from_bundle(id, &bundle)
            .map_err(|e| crate::semantic::storage::StorageError::Rehydrate("mineru".to_owned(), e.to_string()))
    }
}

impl crate::semantic::storage::BundleRehydrator for MineruRehydrator {
    fn rehydrate(
        &self,
        identity: &str,
        artifacts: std::collections::BTreeMap<String, Vec<u8>>,
    ) -> crate::semantic::storage::RouteResult<Box<dyn ProviderArtifactBundle>> {
        Ok(Box::new(MineruArtifactBundle::new(identity, artifacts)))
    }

    fn validate(
        &self,
        artifacts: &std::collections::BTreeMap<String, Vec<u8>>,
    ) -> crate::semantic::storage::RouteResult<()> {
        validate_bundle_artifacts(artifacts)
            .map_err(|e| crate::semantic::storage::StorageError::InvalidEntry(e.to_string()))
    }
}

/// The MinerU-native layout-aware chunker.
///
/// A chunker instance is scoped to one extraction run and carries the run's
/// content + extraction provenance so the produced chunks (the unified
/// [`Chunk<MineruProvenance>`] seam) carry the composed
/// [`ChunkProvenance<MineruProvenance>`]; materialization explicitly converts it
/// to the persisted union.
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
        // Emit one specialized chunk per typed element, deriving a canonical
        // Location (ordinal + bbox) and the provider-local provenance kind.
        input
            .elements
            .iter()
            .enumerate()
            .map(|(i, element)| {
                let (bbox, content) = element.parts();
                let text = content.text();
                let ordinal = u32::try_from(i).unwrap_or(u32::MAX);
                let mut location = Location::flat(ordinal);
                location.bbox = Some(BBox::new(bbox));
                Chunk {
                    text,
                    location,
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: MineruProvenance {
                            kind: Some(content.kind().to_string()),
                        },
                    },
                    metadata: None,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod schema_tests;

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

    fn para(text: &str, bbox: Vec<i64>) -> Element {
        Element::Paragraph {
            bbox,
            content: generated::ParagraphContent {
                paragraph_content: vec![generated::ParagraphParagraphContent {
                    content: text.to_string(),
                    type_: generated::ParagraphParagraphContentType::Text,
                }],
            },
        }
    }

    fn title(text: &str, bbox: Vec<i64>) -> Element {
        Element::Title {
            bbox,
            content: generated::TitleContent {
                level: 1,
                title_content: vec![generated::TitleTitleContent {
                    content: text.to_string(),
                    type_: generated::TitleTitleContentType::Text,
                }],
            },
        }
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
        let doc = MineruDocument {
            id: "doc-1".to_string(),
            elements: vec![para("hello", vec![0, 0, 100, 20])],
            metadata: BTreeMap::new(),
        };
        let chunker = MineruChunker::new(content, extraction, "cfg");
        assert_eq!(chunker.identity().id, "mineru-layout");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "hello");
        assert_eq!(chunks[0].location.bbox, Some(BBox::new([0, 0, 100, 20])));
        assert_eq!(chunks[0].provenance.content.item_key, "ITEM");
        assert_eq!(chunks[0].provenance.provider.kind.as_deref(), Some("paragraph"));
    }

    #[test]
    fn mineru_chunk_provenance_converts_to_persisted_union() {
        // Explicit conversion at materialization: ChunkProvenance<MineruProvenance>
        // -> CanonicalProvenance with the tagged Mineru persisted variant.
        let (content, extraction) = run_provenance();
        let doc = MineruDocument {
            id: "doc-1".to_string(),
            elements: vec![para("x", vec![0, 0, 10, 10])],
            metadata: BTreeMap::new(),
        };
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        let canonical = chunks[0].provenance.clone().into_persisted();
        assert_eq!(canonical.content.item_key, "ITEM");
        assert_eq!(
            canonical.provider,
            PersistedProviderProvenance::Mineru(MineruProvenance {
                kind: Some("paragraph".to_string())
            })
        );
    }
    #[test]
    fn generated_types_deserialize_supported_content_list_fixture() {
        // Task 4.2/4.3: the Typify-generated types deserialize a supported
        // `content_list_v2` fixture and construct a MineruDocument deterministically.
        let fixture = serde_json::json!([[
            { "type": "title", "bbox": [0, 0, 300, 40], "content": { "level": 1, "title_content": [{ "type": "text", "content": "Chapter One" }] } },
            { "type": "paragraph", "bbox": [0, 40, 300, 80], "content": { "paragraph_content": [{ "type": "text", "content": "Hello world." }] } }
        ]]);
        let pages: Vec<Vec<Element>> =
            serde_json::from_value(fixture).expect("generated types must deserialize the content_list_v2 fixture");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 2);
        let doc = MineruDocument::from_content_list("doc-golden", pages);
        assert_eq!(doc.elements.len(), 2);
        assert_eq!(doc.elements[0].parts().1.kind(), "title");
        assert_eq!(doc.elements[1].parts().1.kind(), "paragraph");
        // The chunker derives deterministic text + location from the parsed doc.
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[1].text, "Hello world.");
    }
}
