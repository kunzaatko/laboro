//! MinerU extraction provider (first ContentProvider).
//!
//! MinerU is treated as an external document-extraction/understanding service
//! behind a Rust integration layer. All MinerU-specific types, the artifact
//! bundle, the native chunker, typed provenance, the manual HTTP client, and
//! the `uvx` runtime supervisor live here and must NOT leak into other
//! [`crate::semantic`] modules.
//!
//! ## Structure
//!
//! - [`generated`] — Typify-generated Rust types from version-controlled JSON
//!   Schemas (task 1.3).
//! - [`MineruDocument`] — the concrete provider document, built from
//!   `content_list_v2` parsing (task 2.5).
//! - [`MineruChunker`] — the provider-native chunker over [`MineruDocument`],
//!   producing the unified [`Chunk<MineruProvenance>`] seam.
//! - [`MineruProvenance`] — provider-local typed provenance.
//! - [`MineruArtifactBundle`] — the retention/retrieval artifact bundle.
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

pub(crate) mod client;
pub(crate) mod generated;
pub(crate) mod supervisor;
pub(crate) mod transport;

use crate::semantic::chunking::{BBox, Chunk, Chunker, ChunkerIdentity, ConfigHash, Location};
use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::provenance::{
    ChunkProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, ProviderProvenance,
};

use generated::ContentListV2SchemaElement as MineruElement;

/// A concrete MinerU document.
///
/// MinerU owns its concrete document type; the provider chunker consumes it
/// directly without requiring a shared projection (spec: "V1 SHALL NOT require a
/// provider-neutral Document projection"). Built from the Typify-generated,
/// discriminated `MineruElement` (a `oneOf` union over per-type variants) parsed
/// from `content_list_v2` (task 1.3d / 2.5).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct MineruDocument {
    /// Deterministic identity of the retained source document.
    pub(crate) id: String,
    /// Typed layout elements in reading order (page-aware, bbox-bearing),
    /// parsed from `content_list_v2`.
    pub(crate) elements: Vec<MineruElement>,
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
    /// `content_list_v2` is an array of pages, each an array of `MineruElement`s
    /// in reading order; the document flattens them into a single ordered element
    /// list while retaining the page grouping boundary is unnecessary for the
    /// chunker (each element carries its own layout).
    pub(crate) fn from_content_list(id: impl Into<String>, pages: Vec<Vec<MineruElement>>) -> Self {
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
}

impl MineruElement {
    /// The element's discriminator tag (its top-level `type` value).
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            MineruElement::Algorithm {
                ..
            } => "algorithm",
            MineruElement::Chart {
                ..
            } => "chart",
            MineruElement::Code {
                ..
            } => "code",
            MineruElement::EquationInterline {
                ..
            } => "equation_interline",
            MineruElement::Image {
                ..
            } => "image",
            MineruElement::List {
                ..
            } => "list",
            MineruElement::PageAsideText {
                ..
            } => "page_aside_text",
            MineruElement::PageFooter {
                ..
            } => "page_footer",
            MineruElement::PageFootnote {
                ..
            } => "page_footnote",
            MineruElement::PageHeader {
                ..
            } => "page_header",
            MineruElement::PageNumber {
                ..
            } => "page_number",
            MineruElement::Paragraph {
                ..
            } => "paragraph",
            MineruElement::Table {
                ..
            } => "table",
            MineruElement::Title {
                ..
            } => "title",
        }
    }

    /// The element's bounding box (`[x0, y0, x1, y1]`, or `None` if fewer than
    /// four coordinates are present).
    pub(crate) fn bbox(&self) -> Option<[i32; 4]> {
        let coords: &Vec<i64> = match self {
            MineruElement::Algorithm {
                bbox,
                ..
            }
            | MineruElement::Chart {
                bbox,
                ..
            }
            | MineruElement::Code {
                bbox,
                ..
            }
            | MineruElement::EquationInterline {
                bbox,
                ..
            }
            | MineruElement::Image {
                bbox,
                ..
            }
            | MineruElement::List {
                bbox,
                ..
            }
            | MineruElement::PageAsideText {
                bbox,
                ..
            }
            | MineruElement::PageFooter {
                bbox,
                ..
            }
            | MineruElement::PageFootnote {
                bbox,
                ..
            }
            | MineruElement::PageHeader {
                bbox,
                ..
            }
            | MineruElement::PageNumber {
                bbox,
                ..
            }
            | MineruElement::Paragraph {
                bbox,
                ..
            }
            | MineruElement::Table {
                bbox,
                ..
            }
            | MineruElement::Title {
                bbox,
                ..
            } => bbox,
        };
        if coords.len() != 4 {
            return None;
        }
        let mut out = [0i32; 4];
        for (i, v) in coords.iter().enumerate() {
            out[i] = i32::try_from(*v).unwrap_or(i32::MAX);
        }
        Some(out)
    }

    /// Deterministically derive this element's plain-text content as chunk text.
    pub(crate) fn text(&self) -> String {
        element_text(self)
    }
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
                let text = element.text();
                let ordinal = u32::try_from(i).unwrap_or(u32::MAX);
                let mut location = Location::flat(ordinal);
                if let Some(bbox) = element.bbox().map(BBox::new) {
                    location.bbox = Some(bbox);
                }
                Chunk {
                    text,
                    location,
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: MineruProvenance {
                            kind: Some(element.kind().to_string()),
                        },
                    },
                    metadata: None,
                }
            })
            .collect()
    }
}

/// Deterministically derive the plain-text content of a discriminated MinerU
/// element.
///
/// Selective per-variant extraction: pulls the direct string fields and the
/// text-bearing item vectors (`*_content` items each carry a `.content` string, or
/// a direct `content`/`math_content`/`html` on the variant) in a fixed order.
/// Deterministic so that equal elements produce equal chunk text (part of chunk
/// identity).
fn element_text(element: &MineruElement) -> String {
    let mut parts: Vec<String> = Vec::new();
    // For each variant, extract its text-bearing fields deterministically.
    match element {
        MineruElement::Paragraph {
            content,
            ..
        } => {
            for it in &content.paragraph_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::Title {
            content,
            ..
        } => {
            for it in &content.title_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::Code {
            content,
            ..
        } => {
            for it in &content.code_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::Algorithm {
            content,
            ..
        } => {
            for it in &content.algorithm_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::PageAsideText {
            content,
            ..
        } => {
            for it in &content.page_aside_text_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::PageFooter {
            content,
            ..
        } => {
            for it in &content.page_footer_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::PageFootnote {
            content,
            ..
        } => {
            for it in &content.page_footnote_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::PageHeader {
            content,
            ..
        } => {
            for it in &content.page_header_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::PageNumber {
            content,
            ..
        } => {
            for it in &content.page_number_content {
                if !it.content.trim().is_empty() {
                    parts.push(it.content.trim().to_string());
                }
            }
        }
        MineruElement::List {
            content,
            ..
        } => {
            for item in &content.list_items {
                for it in &item.item_content {
                    if !it.content.trim().is_empty() {
                        parts.push(it.content.trim().to_string());
                    }
                }
            }
        }
        MineruElement::Chart {
            content,
            ..
        } => {
            if !content.content.trim().is_empty() {
                parts.push(content.content.trim().to_string());
            }
        }
        MineruElement::Image {
            content,
            ..
        } => {
            if !content.content.trim().is_empty() {
                parts.push(content.content.trim().to_string());
            }
        }
        MineruElement::EquationInterline {
            content,
            ..
        } => {
            if !content.math_content.trim().is_empty() {
                parts.push(content.math_content.trim().to_string());
            }
        }
        MineruElement::Table {
            content,
            ..
        } => {
            parts.push(content.html.trim().to_string());
        }
    }
    parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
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

    fn para(text: &str, bbox: Vec<i64>) -> MineruElement {
        MineruElement::Paragraph {
            bbox,
            content: generated::ParagraphContent {
                paragraph_content: vec![generated::ParagraphParagraphContent {
                    content: text.to_string(),
                    type_: generated::ParagraphParagraphContentType::Text,
                }],
            },
        }
    }

    fn title(text: &str, bbox: Vec<i64>) -> MineruElement {
        MineruElement::Title {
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
            elements: vec![para("x", vec![])],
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
        let pages: Vec<Vec<MineruElement>> =
            serde_json::from_value(fixture).expect("generated types must deserialize the content_list_v2 fixture");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 2);
        let doc = MineruDocument::from_content_list("doc-golden", pages);
        assert_eq!(doc.elements.len(), 2);
        assert_eq!(doc.elements[0].kind(), "title");
        assert_eq!(doc.elements[1].kind(), "paragraph");
        // The chunker derives deterministic text + location from the parsed doc.
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[1].text, "Hello world.");
    }
}
