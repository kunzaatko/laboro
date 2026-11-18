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
//! - [`generated`] — Typify-generated Rust types and schema-derived structural
//!   accessors from the version-controlled JSON Schemas.
//! - [`elements`] — handwritten provider-specific deterministic text behavior;
//!   structural dispatch and nested types stay generated.
//! - [`MineruDocument`] — the concrete provider document, derived deterministically
//!   from the retained `content_list_v2` bundle artifact (task 5.6).
//! - [`MineruChunker`] — the provider-native chunker over [`MineruDocument`],
//!   producing provider-owned [`MineruChunk`] values.
//! - [`MineruProvenance`] — provider-local typed provenance.
//! - [`MineruChunkMaterialization`] / [`materialize_mineru_chunks`] — the flat
//!   `chunk` payload-part and deterministic [`PointIdentityInputs`]
//!   materialization boundary (tasks 2.6/2.11).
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

use std::collections::BTreeMap;
use std::num::NonZeroU32;

mod cli;
mod elements;
mod generated;

pub(crate) use cli::{MineruCliBackend, MineruCliConfig, MineruCliError, PINNED_MINERU_VERSION};

use crate::semantic::chunking::{BBox, Chunker, ChunkerIdentity, ConfigHash};
use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::payload::{PayloadError, PayloadIndexDeclaration, PayloadPart, PayloadRoot};
use crate::semantic::point_identity::{PointIdentityError, PointIdentityInputs, validate_batch};
use crate::semantic::provenance::{
    ChunkProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, ProviderProvenance,
};
use crate::zotero::indexing_source::{AttachmentFreshnessIdentity, LibraryIdentity};

use generated::ContentListV2SchemaElement as Element;

/// A concrete MinerU document.
///
/// MinerU owns its concrete document type; the provider chunker consumes it
/// directly without requiring a shared projection (spec: "V1 SHALL NOT require a
/// provider-neutral Document projection"). Built from the Typify-generated,
/// discriminated `Element` (a `oneOf` union over per-type variants) parsed
/// from `content_list_v2` (task 1.3d / 2.5).
#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct MineruDocument {
    /// Deterministic identity of the retained source document.
    id: String,
    /// Typed layout elements in reading order, parsed from `content_list_v2`.
    elements: Vec<Element>,
    /// The zero-based extracted-document page of each element (parallel to
    /// `elements`): the `content_list_v2` outer-array index the element was
    /// parsed from. MinerU emits the complete page sequence — including empty
    /// pages as empty arrays — so this index is the authoritative page order.
    element_pages: Vec<usize>,
    /// Provider backend metadata (schema version, fonts, etc.).
    metadata: BTreeMap<String, serde_json::Value>,
}

impl MineruDocument {
    /// Borrow the document identity.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Build a document from a `content_list_v2` payload (pages of elements).
    ///
    /// `content_list_v2` is an array of pages, each an array of `Element`s in
    /// reading order; the document flattens them into a single ordered element
    /// list while retaining each element's originating page index (the outer
    /// array position — empty pages emit empty arrays, so positions are the
    /// complete 0-based page order). Present bounding boxes are length-validated
    /// here; absent and null locations remain unavailable rather than fabricated.
    pub(crate) fn from_content_list(id: impl Into<String>, pages: Vec<Vec<Element>>) -> Result<Self, MineruParseError> {
        let mut elements = Vec::new();
        let mut element_pages = Vec::new();
        for (page, page_elements) in pages.into_iter().enumerate() {
            for element in page_elements {
                validate_element_bbox(page, &element)?;
                elements.push(element);
                element_pages.push(page);
            }
        }
        Ok(Self {
            id: id.into(),
            elements,
            element_pages,
            metadata: BTreeMap::new(),
        })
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
    pub(crate) fn from_bundle(
        id: impl Into<String>,
        bundle: &dyn ProviderArtifactBundle,
    ) -> Result<Self, MineruParseError> {
        let artifact = structured_artifact(bundle).ok_or(MineruParseError::MissingContentListV2)?;
        let pages: Vec<Vec<Element>> =
            serde_json::from_slice(artifact).map_err(|e| MineruParseError::ContentListV2(e.to_string()))?;
        Self::from_content_list(id, pages)
    }
}

fn structured_artifact(bundle: &dyn ProviderArtifactBundle) -> Option<&[u8]> {
    let names: Vec<_> = bundle.manifest().into_iter().filter(|name| name.ends_with("_content_list_v2.json")).collect();
    let [name] = names.as_slice() else {
        return None;
    };
    bundle.artifact(name)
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
    /// An element carried a malformed bounding box (not exactly four
    /// coordinates).
    #[error("malformed element bounding box: {0}")]
    InvalidBBox(String),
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
/// discriminated element shape and every present bbox has exactly four
/// coordinates. Extraction collection, cache publication, and cache reuse all
/// call this so every path applies the same rule.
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
    let pages: Vec<Vec<Element>> =
        serde_json::from_slice(structured_bytes).map_err(|e| MineruParseError::ContentListV2(e.to_string()))?;
    validate_page_bboxes(&pages)?;
    Ok(())
}

/// Validate only present boxes. Absent/null boxes preserve all other element
/// facts; malformed present arrays are invalid artifacts.
fn validate_element_bbox(page: usize, element: &Element) -> Result<(), MineruParseError> {
    if let Some(coords) = element.bbox_coords()
        && coords.len() != 4
    {
        return Err(MineruParseError::InvalidBBox(format!(
            "{} element on page {page} has {} coordinates",
            element.kind(),
            coords.len()
        )));
    }
    Ok(())
}

fn validate_page_bboxes(pages: &[Vec<Element>]) -> Result<(), MineruParseError> {
    for (page, elements) in pages.iter().enumerate() {
        for element in elements {
            validate_element_bbox(page, element)?;
        }
    }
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
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn content_list_v2_names(&self) -> Vec<String> {
        self.artifacts.keys().filter(|n| n.ends_with("_content_list_v2.json")).cloned().collect()
    }

    /// The single unambiguous `content_list_v2` artifact, if exactly one exists.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn content_list_v2_artifact(&self) -> Option<&[u8]> {
        structured_artifact(self)
    }

    /// All Markdown artifact names in this bundle, in canonical order.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn markdown_names(&self) -> Vec<String> {
        self.artifacts.keys().filter(|n| n.ends_with(".md")).cloned().collect()
    }

    /// The single unambiguous Markdown artifact, if exactly one exists.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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

/// One contributing source node of a specialized MinerU chunk: the page it
/// was extracted from, its optional bounding box, and its source types.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MineruChunkNode {
    /// Zero-based extracted-document page of the node.
    pub(crate) page: usize,
    /// The node's bounding box.
    pub(crate) bbox: Option<BBox>,
    /// Structural node type (e.g. `"paragraph"`, `"title"`).
    pub(crate) node_type: &'static str,
    /// Actual nested string-valued source `type` discriminators in encounter order.
    pub(crate) content_types: Vec<String>,
}

/// One specialized chunk emitted by the MinerU layout-aware chunker.
///
/// Provider-owned output (`ocr-chunking-abstractions`: the chunker output
/// "may retain MinerU-specific chunk information"). A chunk MAY aggregate
/// multiple source nodes across multiple pages (each node preserved as its
/// own `MineruChunkNode`); the materializer converts it into point-identity
/// inputs and the flat `chunk` payload part.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MineruChunk {
    /// Deterministic zero-based output ordinal within one chunker run — the
    /// point-identity discriminator.
    pub(crate) ordinal: usize,
    /// Deterministically derived plain-text content.
    pub(crate) text: String,
    /// The contributing source nodes (one for per-element chunks; more when
    /// a chunker aggregates).
    pub(crate) nodes: Vec<MineruChunkNode>,
    /// Typed provider-local provenance (processing/ledger side; the payload
    /// projection keeps only agent-useful facts).
    pub(crate) provenance: ChunkProvenance<MineruProvenance>,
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
    type Output = MineruChunk;

    fn identity(&self) -> ChunkerIdentity {
        self.identity.clone()
    }

    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output> {
        // Emit one specialized chunk per typed element (one contributing
        // node each; aggregation-capable chunkers emit multi-node chunks).
        // The ordinal is the raw enumerate index (usize): identity conversion
        // happens only inside PointIdentityInputs, checked, never saturating.
        input
            .elements
            .iter()
            .zip(input.element_pages.iter().copied())
            .enumerate()
            .map(|(ordinal, (element, page))| {
                let content = element.content_view();
                let node_type = element.kind();
                MineruChunk {
                    ordinal,
                    text: content.text(),
                    nodes: vec![MineruChunkNode {
                        page,
                        bbox: element.bbox_coords().and_then(|coords| BBox::try_from(coords).ok()),
                        node_type,
                        content_types: element.nested_types(),
                    }],
                    provenance: ChunkProvenance {
                        content: self.content.clone(),
                        extraction: self.extraction.clone(),
                        provider: MineruProvenance {
                            kind: Some(node_type.to_string()),
                        },
                    },
                }
            })
            .collect()
    }
}

/// Everything the MinerU chunk materializer needs beyond the chunks
/// themselves: the deterministic identities the point UUID derives from.
#[derive(Debug, Clone)]
pub(crate) struct MineruChunkMaterialization<'a> {
    /// The configured Zotero library.
    pub(crate) library: LibraryIdentity,
    /// The resolved parent item key.
    pub(crate) parent_key: &'a str,
    /// The resolved attachment key.
    pub(crate) attachment_key: &'a str,
    /// The deterministic Zotero-metadata freshness identity.
    pub(crate) freshness: AttachmentFreshnessIdentity,
    /// The extraction-processing identity (from the extraction result).
    pub(crate) extraction_identity: &'a str,
    /// The provider-document identity.
    pub(crate) provider_document_id: &'a str,
    /// The chunker identity (from the chunker that emitted the chunks).
    pub(crate) chunker_identity: &'a ChunkerIdentity,
}

/// MinerU's V1 chunk-payload index declarations (`qdrant-point-contract`):
/// an integer index for `chunk.pages`, keyword indexes for `chunk.node_types`
/// and `chunk.content_types`.
fn mineru_chunk_index_declarations() -> Vec<PayloadIndexDeclaration> {
    use qdrant_client::qdrant::FieldType;
    vec![
        PayloadIndexDeclaration::new("chunk.pages", FieldType::Integer),
        PayloadIndexDeclaration::new("chunk.node_types", FieldType::Keyword),
        PayloadIndexDeclaration::new("chunk.content_types", FieldType::Keyword),
    ]
}

/// Materialization failure at the MinerU chunk → point-identity/payload
/// boundary.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MineruMaterializationError {
    /// Point-identity construction failed (invalid keys, empty identity
    /// fields, or ordinal overflow).
    #[error(transparent)]
    PointIdentity(#[from] PointIdentityError),
    /// The flat chunk payload part failed payload-boundary validation.
    #[error(transparent)]
    Payload(#[from] PayloadError),
}

/// Materialize one specialized MinerU chunk into its deterministic
/// point-identity inputs and flat `chunk` payload part.
///
/// The flat object carries `content`, `ordinal`, `pages`, `semantic_paths` and
/// `node_types`; it includes `bounding_boxes` and `content_types` only when
/// those source facts exist. It never carries a duplicate chunk ID or
/// operational provider/extraction/document/chunker/cache identities — those
/// live in the point identity and ledger provenance.
pub(crate) fn materialize_mineru_chunk(
    chunk: &MineruChunk,
    context: &MineruChunkMaterialization<'_>,
) -> Result<(PointIdentityInputs, PayloadPart), MineruMaterializationError> {
    let inputs = PointIdentityInputs::new(
        context.library,
        context.parent_key,
        context.attachment_key,
        context.freshness.clone(),
        crate::semantic::provider::ProviderId::Mineru,
        context.extraction_identity,
        context.provider_document_id,
        // The chunker identity string carries id AND version: a chunker whose
        // algorithm changes with only a version bump must produce a new point
        // set (the config digest carries the configuration fingerprint).
        &format!("{}@{}", context.chunker_identity.id, context.chunker_identity.version),
        &context.chunker_identity.config_hash.to_string(),
        chunk.ordinal,
    )?;
    // Aggregate the contributing nodes into the fixed-cardinality arrays:
    // per-node {page, bbox} pairs and per-node type/path facts; `pages` lists
    // the distinct pages in first-seen node order.
    let mut pages: Vec<usize> = Vec::new();
    let mut bounding_boxes = Vec::with_capacity(chunk.nodes.len());
    let mut semantic_paths = Vec::with_capacity(chunk.nodes.len());
    let mut node_types = Vec::with_capacity(chunk.nodes.len());
    let mut content_types: Vec<String> = Vec::new();
    for node in &chunk.nodes {
        if !pages.contains(&node.page) {
            pages.push(node.page);
        }
        if let Some(bbox) = node.bbox {
            bounding_boxes.push(serde_json::json!({ "page": node.page, "bbox": bbox.coordinates() }));
        }
        semantic_paths.push(serde_json::json!([node.node_type]));
        node_types.push(node.node_type);
        for content_type in &node.content_types {
            if !content_types.contains(content_type) {
                content_types.push(content_type.clone());
            }
        }
    }
    let mut payload = serde_json::Map::new();
    payload.insert("content".to_owned(), serde_json::json!(chunk.text));
    payload.insert("ordinal".to_owned(), serde_json::json!(chunk.ordinal));
    payload.insert("pages".to_owned(), serde_json::json!(pages));
    if !bounding_boxes.is_empty() {
        payload.insert("bounding_boxes".to_owned(), serde_json::Value::Array(bounding_boxes));
    }
    payload.insert("semantic_paths".to_owned(), serde_json::json!(semantic_paths));
    payload.insert("node_types".to_owned(), serde_json::json!(node_types));
    if !content_types.is_empty() {
        payload.insert("content_types".to_owned(), serde_json::json!(content_types));
    }
    let part = PayloadPart::new(
        PayloadRoot::Chunk,
        MINERU_CHUNK_PAYLOAD_VERSION,
        serde_json::Value::Object(payload),
        mineru_chunk_index_declarations(),
    )?;
    Ok((inputs, part))
}

/// Materialize a whole chunker run: batch-validates ordinal uniqueness and
/// checked ordinal conversion before any SQLite/embedding/Qdrant work
/// (`qdrant-point-contract`: "batch validation checks every usize ordinal").
pub(crate) fn materialize_mineru_chunks(
    chunks: &[MineruChunk],
    context: &MineruChunkMaterialization<'_>,
) -> Result<Vec<(PointIdentityInputs, PayloadPart)>, MineruMaterializationError> {
    let materialized: Vec<(PointIdentityInputs, PayloadPart)> =
        chunks.iter().map(|chunk| materialize_mineru_chunk(chunk, context)).collect::<Result<_, _>>()?;
    let identities: Vec<PointIdentityInputs> = materialized.iter().map(|(inputs, _)| inputs.clone()).collect();
    validate_batch(&identities)?;
    Ok(materialized)
}

/// The MinerU chunk-payload version. A bump marks affected point payloads
/// stale for deterministic replacement.
pub(crate) const MINERU_CHUNK_PAYLOAD_VERSION: NonZeroU32 = NonZeroU32::MIN.saturating_add(1);

/// Provider-owned parser compatibility identifier. This is intentionally
/// distinct from the chunk payload version and is not an orchestration policy.
pub(crate) const MINERU_PARSER_SCHEMA_ID: &str = "content_list_v2/2";

/// Identity for a newly materialized provider document. The caller supplies
/// opaque canonical source-identity bytes, not source content or storage paths.
/// Keep an established ledger identity verbatim when reusing the same document.
pub(crate) fn derive_document_identity(
    source_identity: &[u8],
    processing_identity: &str,
) -> Result<String, crate::semantic::extraction::LengthPrefixError> {
    use crate::semantic::extraction::hash_u32_prefixed;
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(b"zotero-mcp/mineru-document/v1\0");
    hash_u32_prefixed(&mut digest, "source identity", source_identity)?;
    hash_u32_prefixed(&mut digest, "extraction processing identity", processing_identity.as_bytes())?;
    hash_u32_prefixed(&mut digest, "parser schema identity", MINERU_PARSER_SCHEMA_ID.as_bytes())?;
    Ok(hex::encode(digest.finalize()))
}

#[cfg(test)]
mod schema_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn provider_document_identity_has_a_golden_path_independent_encoding() {
        let expected = "99a4eee029d32895e31cbb5457152b15ac5326e11e217c0a477ddf9a13ebae5c";
        assert_eq!(super::derive_document_identity(&[1, 2, 3], "processing").expect("identity"), expected);
        assert_eq!(super::derive_document_identity(&[1, 2, 3], "processing").expect("same source"), expected);
        assert_ne!(super::derive_document_identity(&[1, 2, 4], "processing").expect("new source"), expected);
        assert_ne!(super::derive_document_identity(&[1, 2, 3], "new processing").expect("new processing"), expected);
    }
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
                parser_schema: MINERU_PARSER_SCHEMA_ID.to_string(),
            },
        )
    }

    fn para(text: &str, bbox: Vec<i64>) -> Element {
        Element::Paragraph {
            bbox: Some(bbox),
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
            bbox: Some(bbox),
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
        let doc = MineruDocument::from_content_list("doc-1", vec![vec![para("hello", vec![0, 0, 100, 20])]])
            .expect("document");
        let chunker = MineruChunker::new(content, extraction, "cfg");
        assert_eq!(chunker.identity().id, "mineru-layout");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "hello");
        assert_eq!(chunks[0].nodes.len(), 1);
        assert_eq!(chunks[0].nodes[0].bbox, Some(BBox::new([0, 0, 100, 20])));
        assert_eq!(chunks[0].nodes[0].node_type, "paragraph");
        assert_eq!(chunks[0].nodes[0].content_types, ["text"]);
        assert_eq!(chunks[0].provenance.content.item_key, "ITEM");
        assert_eq!(chunks[0].provenance.provider.kind.as_deref(), Some("paragraph"));
    }

    #[test]
    fn mineru_chunker_preserves_page_order_from_the_outer_array() {
        // Two pages: a title on page 0 and a paragraph on page 1 — the outer
        // array position is the authoritative 0-based page order.
        let (content, extraction) = run_provenance();
        let doc = MineruDocument::from_content_list(
            "doc-1",
            vec![vec![title("Chapter", vec![0, 0, 300, 40])], vec![para("On the second page", vec![0, 0, 300, 80])]],
        )
        .expect("document");
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&doc);
        assert_eq!(chunks[0].nodes[0].page, 0);
        assert_eq!(chunks[1].nodes[0].page, 1);
        // Empty leading pages still shift later elements' pages.
        let doc_with_blank = MineruDocument::from_content_list(
            "doc-2",
            vec![vec![], vec![], vec![para("After blanks", vec![0, 0, 10, 10])]],
        )
        .expect("document");
        let chunks = chunker.chunk(&doc_with_blank);
        assert_eq!(chunks[0].nodes[0].page, 2, "empty pages emit empty arrays; positions stay page-true");
    }

    #[test]
    fn malformed_bboxes_are_rejected_at_document_construction() {
        for coordinates in [vec![], vec![0, 0, 10], vec![0, 0, 10, 10, 20]] {
            let element: Element = serde_json::from_value(serde_json::json!({
                "type": "paragraph",
                "bbox": coordinates,
                "content": { "paragraph_content": [] }
            }))
            .expect("integer arrays of any width remain typed input");
            let bad = MineruDocument::from_content_list("doc-bad", vec![vec![element]]);
            assert!(matches!(bad, Err(MineruParseError::InvalidBBox(_))), "expected InvalidBBox, got {bad:?}");
        }

        // Even a manually assembled invalid test value is accessed safely:
        // no panic and no synthesized origin box. Production construction is
        // private and must pass through `from_content_list`.
        let invalid = para("unsafe test input", vec![0, 0, 10]);
        let document = MineruDocument {
            id: "test-only-invalid".to_owned(),
            elements: vec![invalid],
            element_pages: vec![0],
            metadata: BTreeMap::new(),
        };
        let (content, extraction) = run_provenance();
        let chunk = MineruChunker::new(content, extraction, "cfg").chunk(&document).remove(0);
        assert_eq!(chunk.nodes[0].bbox, None);
    }

    #[test]
    fn optional_bbox_is_shared_by_document_bundle_and_cache_validation() {
        use crate::semantic::storage::BundleRehydrator;

        let paragraph = |bbox: Option<serde_json::Value>| {
            let mut element = serde_json::json!({
                "type": "paragraph",
                "content": { "paragraph_content": [{ "type": "text", "content": "located text" }] }
            });
            if let Some(bbox) = bbox {
                element["bbox"] = bbox;
            }
            element
        };
        let artifacts = |element: serde_json::Value| {
            BTreeMap::from([
                ("document.md".to_owned(), b"# document".to_vec()),
                (
                    "document_content_list_v2.json".to_owned(),
                    serde_json::to_vec(&serde_json::json!([[element]])).expect("encode fixture"),
                ),
            ])
        };

        for bbox in [None, Some(serde_json::Value::Null)] {
            let raw = paragraph(bbox);
            let pages: Vec<Vec<Element>> =
                serde_json::from_value(serde_json::json!([[raw.clone()]])).expect("missing/null bbox deserializes");
            let doc = MineruDocument::from_content_list("doc", pages).expect("unlocated document");
            let (content, extraction) = run_provenance();
            let chunks = MineruChunker::new(content, extraction, "cfg").chunk(&doc);
            assert_eq!(chunks[0].nodes[0].bbox, None);

            let bundle = artifacts(raw);
            assert!(validate_bundle_artifacts(&bundle).is_ok());
            assert!(BundleRehydrator::validate(&MineruRehydrator, &bundle).is_ok());
            let retained = MineruArtifactBundle::new("doc", bundle.clone());
            assert!(MineruDocument::from_bundle("doc", &retained).is_ok());
            assert!(MineruRehydrator.rehydrate_document("doc", bundle).is_ok());
        }

        let zero = paragraph(Some(serde_json::json!([0, 0, 0, 0])));
        let pages: Vec<Vec<Element>> = serde_json::from_value(serde_json::json!([[zero.clone()]])).expect("zero bbox");
        let doc = MineruDocument::from_content_list("zero", pages).expect("real zero location");
        let (content, extraction) = run_provenance();
        let chunks = MineruChunker::new(content, extraction, "cfg").chunk(&doc);
        assert_eq!(chunks[0].nodes[0].bbox, Some(BBox::new([0, 0, 0, 0])));
        assert!(validate_bundle_artifacts(&artifacts(zero)).is_ok());

        for invalid_bbox in [serde_json::json!([]), serde_json::json!([0, 0, 1]), serde_json::json!([0, 0, 1, 2, 3])] {
            let raw = paragraph(Some(invalid_bbox));
            let bundle = artifacts(raw);
            assert!(matches!(validate_bundle_artifacts(&bundle), Err(MineruParseError::InvalidBBox(_))));
            assert!(BundleRehydrator::validate(&MineruRehydrator, &bundle).is_err());
        }
        for invalid_coordinate in [serde_json::json!([0, 0, "1", 2]), serde_json::json!([0, 0, 1.5, 2])] {
            let raw = paragraph(Some(invalid_coordinate));
            assert!(serde_json::from_value::<Element>(raw.clone()).is_err());
            assert!(matches!(validate_bundle_artifacts(&artifacts(raw)), Err(MineruParseError::ContentListV2(_))));
        }

        let oversized = para("large", vec![i64::MAX, 0, 1, 2]);
        let doc = MineruDocument::from_content_list("large", vec![vec![oversized]]).expect("four coordinate box");
        let (content, extraction) = run_provenance();
        let chunks = MineruChunker::new(content, extraction, "cfg").chunk(&doc);
        assert_eq!(chunks[0].nodes[0].bbox, Some(BBox::new([i32::MAX, 0, 1, 2])));
    }

    #[test]
    fn nested_type_visitors_collect_actual_discriminators_in_order() {
        let paragraph: Element = serde_json::from_value(serde_json::json!({
            "type": "paragraph",
            "bbox": null,
            "content": {"paragraph_content": [
                {"type":"text","content":"first"},
                {"type":"equation_inline","content":"x"},
                {"type":"text","content":"again"}
            ]}
        }))
        .expect("mixed paragraph");
        assert_eq!(paragraph.kind(), "paragraph");
        assert_eq!(paragraph.nested_types(), ["text", "equation_inline"]);

        let list: Element = serde_json::from_value(serde_json::json!({
            "type": "list",
            "bbox": [0,0,1,1],
            "content": {"list_type":"reference_list", "list_items":[
                {"item_type":"text", "item_content":[
                    {"type":"text","content":"one"}, {"type":"text","content":"two"}
                ]},
                {"item_type":"text", "item_content":[{"type":"text","content":"three"}]}
            ]}
        }))
        .expect("list element");
        assert_eq!(list.nested_types(), ["text"]);

        let image: Element = serde_json::from_value(serde_json::json!({
            "type":"image",
            "content": {
                "image_source":{"path":"image.png"}, "content":"",
                "image_caption":[{"type":"text","content":"caption"}],
                "image_footnote":[{"type":"equation_inline","content":"x"},{"type":"text","content":"note"}]
            }
        }))
        .expect("image caption and footnote");
        assert_eq!(image.nested_types(), ["text", "equation_inline"]);

        let table: Element = serde_json::from_value(serde_json::json!({
            "type":"table",
            "content": {
                "image_source":{"path":"table.png"},
                "table_caption":[{"type":"text","content":"caption"}],
                "table_footnote":[
                    {"z_child":{"type":"nested_z"},"type":"footnote"},
                    {"type":7,"a_child":{"type":"nested_a"}}
                ],
                "html":"<table></table>", "table_type":"simple_table", "table_nest_level":0
            }
        }))
        .expect("table with unconstrained footnote");
        assert_eq!(table.nested_types(), ["text", "footnote", "nested_z", "nested_a"]);

        let equation: Element = serde_json::from_value(serde_json::json!({
            "type":"equation_interline",
            "content":{"image_source":{"path":"equation.png"},"math_content":"x","math_type":"latex"}
        }))
        .expect("equation with only scalar math");
        assert!(equation.nested_types().is_empty());
    }

    #[test]
    fn mineru_chunk_provenance_converts_to_persisted_union() {
        // Explicit conversion at materialization: ChunkProvenance<MineruProvenance>
        // -> CanonicalProvenance with the tagged Mineru persisted variant.
        let (content, extraction) = run_provenance();
        let doc =
            MineruDocument::from_content_list("doc-1", vec![vec![para("x", vec![0, 0, 10, 10])]]).expect("document");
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
        let doc = MineruDocument::from_content_list("doc-golden", pages).expect("document");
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

    // ---- Task 2.6/2.11/4.4/4.13: materialization boundary -------------------

    fn test_chunker_identity() -> &'static ChunkerIdentity {
        static TEST_CHUNKER_IDENTITY: std::sync::LazyLock<ChunkerIdentity> =
            std::sync::LazyLock::new(|| ChunkerIdentity {
                id: "mineru-layout",
                version: 1,
                config_hash: ConfigHash::from_canonical(b"cfg"),
            });
        &TEST_CHUNKER_IDENTITY
    }

    fn materialization_context<'a>(chunker_identity: &'a ChunkerIdentity) -> MineruChunkMaterialization<'a> {
        MineruChunkMaterialization {
            library: LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 42),
            parent_key: "PARENT01",
            attachment_key: "ATTACH01",
            freshness: AttachmentFreshnessIdentity::new(
                LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 42),
                "ATTACH01",
                "Report.pdf",
                None,
                None,
                None,
            )
            .expect("freshness"),
            extraction_identity: "mineru@3.4.5::config=abc",
            provider_document_id: "doc-1",
            chunker_identity,
        }
    }

    fn two_page_document() -> MineruDocument {
        MineruDocument::from_content_list(
            "doc-1",
            vec![vec![title("Chapter", vec![0, 0, 300, 40])], vec![para("Body text", vec![0, 0, 300, 80])]],
        )
        .expect("document")
    }

    #[test]
    fn materialized_chunk_payload_is_flat_and_carries_source_structure() {
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&two_page_document());
        let (_, part) = materialize_mineru_chunk(&chunks[1], &materialization_context(test_chunker_identity()))
            .expect("materializes");
        let value = serde_json::Value::Object(part.value.clone());
        assert_eq!(
            value,
            serde_json::json!({
                "content": "Body text",
                "ordinal": 1,
                "pages": [1],
                "bounding_boxes": [ { "page": 1, "bbox": [0, 0, 300, 80] } ],
                "semantic_paths": [["paragraph"]],
                "node_types": ["paragraph"],
                "content_types": ["text"],
            })
        );
        // No singular-key alternatives and no duplicate chunk ID.
        assert!(!part.value.contains_key("page"));
        assert!(!part.value.contains_key("id"));
        assert!(!part.value.contains_key("chunk_id"));
        // No operational identities leak into the payload.
        for forbidden in ["provider", "extraction", "document", "chunker", "config", "cache", "artifact", "schema"] {
            assert!(!part.value.contains_key(forbidden), "{forbidden} must not appear in the chunk payload");
        }
    }

    #[test]
    fn point_identity_ignores_content_and_location_but_discriminates_ordinals() {
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&two_page_document());
        let context = materialization_context(test_chunker_identity());
        let (first, _) = materialize_mineru_chunk(&chunks[0], &context).expect("materializes");
        let (second, second_part) = materialize_mineru_chunk(&chunks[1], &context).expect("materializes");
        // Different ordinals -> distinct deterministic UUIDs.
        assert_ne!(first.point_uuid().expect("uuid"), second.point_uuid().expect("uuid"));

        // Content AND location changes (same ordinal) do NOT change the UUID;
        // the payload content does change.
        let mut edited = two_page_document();
        edited.elements[1] = para("Entirely different text", vec![5, 5, 250, 50]);
        edited.element_pages[1] = 4;
        let edited_chunks = chunker.chunk(&edited);
        let (edited_identity, edited_part) =
            materialize_mineru_chunk(&edited_chunks[1], &context).expect("materializes");
        assert_eq!(second.point_uuid().expect("uuid"), edited_identity.point_uuid().expect("uuid"));
        assert_ne!(
            serde_json::Value::Object(second_part.value.clone()),
            serde_json::Value::Object(edited_part.value.clone()),
            "payload content and location do change"
        );
    }

    #[test]
    fn chunker_version_changes_point_identity() {
        // The chunker identity string carries id AND version: a version-only
        // bump (same id, same config) must produce a new point set.
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&two_page_document());
        let (v1, _) = materialize_mineru_chunk(&chunks[0], &materialization_context(test_chunker_identity()))
            .expect("materializes");
        let versioned = ChunkerIdentity {
            id: "mineru-layout",
            version: 2,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let context = materialization_context(&versioned);
        let (v2, _) = materialize_mineru_chunk(&chunks[0], &context).expect("materializes");
        assert_ne!(v1.point_uuid().expect("uuid"), v2.point_uuid().expect("uuid"));
    }

    #[test]
    fn multi_node_multi_page_chunks_materialize_cardinality_correct_arrays() {
        // A chunk aggregating two nodes across two pages (the aggregation
        // shape the point contract requires MinerU chunks to support).
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let mut chunks = chunker.chunk(&two_page_document());
        // Fold the second element's node into the first chunk.
        let second_node = chunks[1].nodes[0].clone();
        chunks[0].nodes.push(second_node);
        let (_, part) = materialize_mineru_chunk(&chunks[0], &materialization_context(test_chunker_identity()))
            .expect("materializes");
        let value = serde_json::Value::Object(part.value.clone());
        assert_eq!(
            value,
            serde_json::json!({
                "content": "Chapter",
                "ordinal": 0,
                "pages": [0, 1],
                "bounding_boxes": [
                    { "page": 0, "bbox": [0, 0, 300, 40] },
                    { "page": 1, "bbox": [0, 0, 300, 80] },
                ],
                "semantic_paths": [["title"], ["paragraph"]],
                "node_types": ["title", "paragraph"],
                "content_types": ["text"],
            })
        );
        // Two nodes on the SAME page deduplicate `pages` but keep both
        // bounding-box pairs.
        let mut same_page = chunks[0].clone();
        same_page.nodes[1].page = 0;
        let (_, part) = materialize_mineru_chunk(&same_page, &materialization_context(test_chunker_identity()))
            .expect("materializes");
        assert_eq!(part.value.get("pages"), Some(&serde_json::json!([0])));
        assert_eq!(part.value.get("bounding_boxes").and_then(|b| b.as_array()).map(|a| a.len()), Some(2));
    }

    #[test]
    fn mixed_location_nodes_keep_pages_and_flatten_content_types_once() {
        let unlocated: Element = serde_json::from_value(serde_json::json!({
            "type":"paragraph",
            "content":{"paragraph_content":[
                {"type":"text","content":"first"},
                {"type":"equation_inline","content":"x"}
            ]}
        }))
        .expect("unlocated paragraph");
        let located = para("second", vec![1, 2, 3, 4]);
        let doc = MineruDocument::from_content_list("mixed", vec![vec![unlocated], vec![located]])
            .expect("mixed location document");
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let mut chunks = chunker.chunk(&doc);
        let second_node = chunks[1].nodes[0].clone();
        chunks[0].nodes.push(second_node);

        let (_, part) = materialize_mineru_chunk(&chunks[0], &materialization_context(test_chunker_identity()))
            .expect("materializes mixed locations");
        assert_eq!(part.value.get("pages"), Some(&serde_json::json!([0, 1])));
        assert_eq!(part.value.get("bounding_boxes"), Some(&serde_json::json!([{ "page": 1, "bbox": [1, 2, 3, 4] }])));
        assert_eq!(part.value.get("content_types"), Some(&serde_json::json!(["text", "equation_inline"])));
        assert_eq!(part.value.get("node_types"), Some(&serde_json::json!(["paragraph", "paragraph"])));

        let equation: Element = serde_json::from_value(serde_json::json!({
            "type":"equation_interline",
            "content":{"image_source":{"path":"equation.png"},"math_content":"x","math_type":"latex"}
        }))
        .expect("equation without nested type");
        let doc = MineruDocument::from_content_list("empty-facts", vec![vec![equation]])
            .expect("unlocated equation document");
        let chunks = chunker.chunk(&doc);
        let (_, part) = materialize_mineru_chunk(&chunks[0], &materialization_context(test_chunker_identity()))
            .expect("materializes empty facts");
        assert_eq!(part.value.get("pages"), Some(&serde_json::json!([0])));
        assert!(!part.value.contains_key("bounding_boxes"));
        assert!(!part.value.contains_key("content_types"));
        assert_eq!(part.value.get("node_types"), Some(&serde_json::json!(["equation_interline"])));
        assert_eq!(MINERU_CHUNK_PAYLOAD_VERSION.get(), 2);
        assert_eq!(MINERU_PARSER_SCHEMA_ID, "content_list_v2/2");
    }

    #[test]
    fn batch_materialization_rejects_duplicate_ordinals() {
        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let mut chunks = chunker.chunk(&two_page_document());
        // Forge a duplicate ordinal within one run.
        chunks[1].ordinal = 0;
        let err = materialize_mineru_chunks(&chunks, &materialization_context(test_chunker_identity())).unwrap_err();
        assert!(
            matches!(
                err,
                MineruMaterializationError::PointIdentity(PointIdentityError::DuplicateOrdinal {
                    ordinal: 0,
                    ..
                })
            ),
            "expected DuplicateOrdinal, got {err}"
        );
    }

    #[test]
    fn materialized_chunks_compose_with_zotero_parts_into_one_payload() {
        use crate::semantic::payload::compose_payload;
        use crate::semantic::zotero_payload::attachment_part;
        use crate::zotero::indexing_source::{
            AttachmentMediaType, AttachmentSource, ObjectVersion, ObservationSource, ResolvedAttachmentTarget,
            ZoteroObservationIdentity,
        };

        let (content, extraction) = run_provenance();
        let chunker = MineruChunker::new(content, extraction, "cfg");
        let chunks = chunker.chunk(&two_page_document());
        let materialized = materialize_mineru_chunks(&chunks, &materialization_context(test_chunker_identity()))
            .expect("materializes");
        let (_, chunk_part) = &materialized[0];

        let target = ResolvedAttachmentTarget::new(
            LibraryIdentity::new(crate::zotero::indexing_source::LibraryType::Users, 42),
            "ATTACH01".to_string(),
            "PARENT01".to_string(),
            ObjectVersion(3),
            ZoteroObservationIdentity::new(ObservationSource::Local, Some(ObjectVersion(3)), None),
            AttachmentMediaType::from_declared(Some("application/pdf")),
            Some("Report.pdf".to_string()),
            None,
            None,
            None,
            None,
            AttachmentSource::WebBinary {
                filename: Some("Report.pdf".to_string()),
                content_type: Some("application/pdf".to_string()),
                byte_length: Some(2048),
            },
        )
        .expect("target");
        let attachment = attachment_part(&target).expect("part");
        let composed = compose_payload(&[attachment, chunk_part.clone()]).expect("composes");
        assert!(composed.get("zotero").is_some_and(|z| z.get("attachment").is_some()));
        assert!(composed.get("chunk").is_some_and(|c| c.get("content").is_some()));
    }
}
