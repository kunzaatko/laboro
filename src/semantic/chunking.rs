//! Common semantic chunk contracts.
//!
//! This is the single shared chunk-contract module required by
//! `ocr-chunking-abstractions`/spec.md ("Shared chunk contracts SHALL be
//! separate from provider-specific implementations"): it owns the shared
//! [`Chunker`] trait, specialized-chunk materialization, the canonical
//! [`IndexChunk`], the canonical [`Location`], and the chunk-metadata
//! envelope.
//!
//! V1 does NOT define a shared provider-neutral `Document` (see spec: "V1 SHALL
//! NOT require a provider-neutral Document projection"). Each ContentProvider
//! owns its concrete document and chunker; generic code here consumes only the
//! canonical contracts below. Provider-specific chunkers live inside their
//! provider submodule (e.g. `crate::semantic::extraction::mineru`) and implement
//! the shared contracts without causing generic storage or retrieval modules to
//! import provider types.

#![expect(dead_code, reason = "Phase-1 semantic chunk contracts consumed by later pipeline phases")]

use std::collections::BTreeMap;
use std::fmt;

use sha2::{Digest, Sha256};

use crate::semantic::provenance::{CanonicalProvenance, ChunkProvenance, ProviderProvenance};

/// A deterministic hash of a chunker's configuration.
///
/// Config identity is a fixed 256-bit hash (SHA-256), not an opaque string or
/// UUID, so it is stable across processes and toolchains, cheap to compare, and
/// immune to formatting/encoding ambiguity. It is computed from a versioned
/// canonical encoding of the configuration, so semantically equal configurations
/// hash identically. Serialized as a lowercase hex string via `hex::serde`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct ConfigHash(#[serde(with = "hex::serde")] [u8; 32]);

impl ConfigHash {
    /// Compute the canonical config hash of a versioned byte encoding.
    ///
    /// The caller supplies the canonical, version-prefixed bytes representing
    /// the configuration; SHA-256 over a domain tag makes equal configurations
    /// produce identical hashes while staying collision-resistant.
    pub(crate) fn from_canonical(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"zotero-mcp/chunker-config/v1\0");
        hasher.update(bytes);
        Self(hasher.finalize().into())
    }

    /// Borrow the raw 32-byte digest.
    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ConfigHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

/// A zero-based ordinal of a position in the source content surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct Ordinal(u32);

impl Ordinal {
    pub(crate) fn new(value: u32) -> Self {
        Self(value)
    }

    pub(crate) fn value(self) -> u32 {
        self.0
    }
}

/// Error produced by an invalid [`TextRange`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum RangeError {
    #[error("text range start {start} must not exceed end {end}")]
    StartAfterEnd {
        start: u32,
        end: u32,
    },
}

/// A character range `[start, end)` within a segment (allows empty ranges where
/// `start == end`). Enforced `start <= end` via [`TextRange::try_new`];
/// deserialization routes through the same validation via `#[serde(try_from)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RawTextRange")]
pub(crate) struct TextRange {
    start: u32,
    end: u32,
}

/// Raw, unvalidated deserialization shape for [`TextRange`].
#[derive(serde::Deserialize)]
struct RawTextRange {
    start: u32,
    end: u32,
}

impl TryFrom<RawTextRange> for TextRange {
    type Error = RangeError;
    fn try_from(raw: RawTextRange) -> Result<Self, Self::Error> {
        TextRange::try_new(raw.start, raw.end)
    }
}

impl TextRange {
    pub(crate) fn try_new(start: u32, end: u32) -> Result<Self, RangeError> {
        if start > end {
            return Err(RangeError::StartAfterEnd {
                start,
                end,
            });
        }
        Ok(Self {
            start,
            end,
        })
    }

    pub(crate) fn start(self) -> u32 {
        self.start
    }

    pub(crate) fn end(self) -> u32 {
        self.end
    }
}

/// A 1-based page anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u32")]
pub(crate) struct PageNumber(u32);

impl PageNumber {
    /// Create a page number, rejecting a non-positive (0) page.
    pub(crate) fn try_new(value: u32) -> Result<Self, InvalidPageNumber> {
        if value == 0 {
            return Err(InvalidPageNumber(value));
        }
        Ok(Self(value))
    }

    /// The underlying 1-based page value.
    pub(crate) fn value(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for PageNumber {
    type Error = InvalidPageNumber;
    fn try_from(value: u32) -> Result<Self, Self::Error> {
        PageNumber::try_new(value)
    }
}

/// Error produced by an invalid page number.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("page number must be >= 1, got {0}")]
pub(crate) struct InvalidPageNumber(u32);

/// A bounding box `[x0, y0, x1, y1]` (exactly four elements).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct BBox([i32; 4]);

/// Error produced when a bounding box cannot be built from a coordinate slice.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("bbox requires exactly four coordinates, got {0}")]
pub(crate) struct BBoxLength(usize);

impl TryFrom<&[i64]> for BBox {
    type Error = BBoxLength;

    fn try_from(coords: &[i64]) -> Result<Self, Self::Error> {
        if coords.len() != 4 {
            return Err(BBoxLength(coords.len()));
        }
        let mut out = [0i32; 4];
        for (i, v) in coords.iter().enumerate() {
            // An out-of-range coordinate is clamped rather than failing; a
            // provider bbox outside i32 range is treated as the max.
            out[i] = i32::try_from(*v).unwrap_or(i32::MAX);
        }
        Ok(Self(out))
    }
}

impl BBox {
    pub(crate) fn new(points: [i32; 4]) -> Self {
        Self(points)
    }

    pub(crate) fn x0(self) -> i32 {
        self.0[0]
    }

    pub(crate) fn y0(self) -> i32 {
        self.0[1]
    }

    pub(crate) fn x1(self) -> i32 {
        self.0[2]
    }

    pub(crate) fn y1(self) -> i32 {
        self.0[3]
    }
}

/// Stable identity / version / configuration hash of a chunker.
///
/// Used to build deterministic chunk identities and cache keys. The
/// configuration identity is a stable hash (see [`ConfigHash`]); equal
/// configurations hash identically.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ChunkerIdentity {
    /// Stable chunker name.
    pub(crate) id: &'static str,
    /// Chunker version.
    pub(crate) version: u32,
    /// Configuration identity as a deterministic hash.
    pub(crate) config_hash: ConfigHash,
}

/// The shared chunker runtime seam.
///
/// - Uses associated [`Chunker::Input`] and [`Chunker::Output`] types.
/// - Borrows its input (the associated `Input` type is a lifetime-parameterized
///   GAT so providers can borrow without copying).
/// - Exposes a stable identity, version, and configuration fingerprint.
/// - The associated input type is intentionally NOT named `Source` (`Source` is
///   reserved elsewhere for unrelated transport/provenance concepts).
///
/// Built-in chunkers are selected as part of a whole provider pipeline, not as
/// an independently configurable provider/chunker compatibility matrix (see
/// spec: "Provider selection SHALL select whole provider pipelines"). For that
/// reason each provider's chunker here is concrete and this trait is not
/// required to be object-safe.
pub(crate) trait Chunker {
    /// The typed input this chunker accepts, borrowed via a GAT lifetime.
    type Input<'a>;
    /// The specialized chunk type this chunker emits.
    type Output: Sized;

    /// Stable identity, version, and configuration fingerprint.
    fn identity(&self) -> ChunkerIdentity;

    /// Chunk a provider document into specialized chunks.
    ///
    /// Implementations borrow their input (`Self::Input<'a>`) and produce owned
    /// `Output` chunks.
    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output>;
}

/// The unified specialized-chunk seam.
///
/// All built-in providers emit the same [`Chunk`] type — a single
/// seam where only the typed provider provenance `T` and the derived chunk
/// identity differ between providers. Provider-specific facts ride inside `T`
/// (the provider's [`ProviderProvenance`]); the shared fields (ordered text,
/// canonical location, composed provenance) are common to every provider. This
/// avoids a distinct provider-specific chunk struct and keeps materialization a
/// single generic path.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chunk<T: ProviderProvenance> {
    /// Normalized text for this chunk.
    pub(crate) text: String,
    /// Canonical location grounding this chunk (ordinal + optional layout).
    pub(crate) location: Location,
    /// Typed provider-local composed provenance.
    pub(crate) provenance: ChunkProvenance<T>,
    /// Optional validated namespaced chunk metadata (validated at materialization).
    pub(crate) metadata: Option<ChunkMetadata>,
}

/// Canonical location grounding a chunk in a source content surface.
///
/// Always supports deterministic ordered-text grounding (an ordinal and an
/// optional in-segment character range). MAY include optional layout
/// enrichment (page, bbox, semantic path, node reference) when a provider
/// supplies it. A text-only source leaves the layout fields absent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Location {
    /// Zero-based ordinal of the originating content position.
    pub(crate) ordinal: Ordinal,
    /// Optional character range `[start, end)`.
    pub(crate) range: Option<TextRange>,
    /// Optional 1-based page anchor.
    pub(crate) page: Option<PageNumber>,
    /// Optional bounding box `[x0, y0, x1, y1]`.
    pub(crate) bbox: Option<BBox>,
    /// Optional semantic path within a provider-document hierarchy.
    pub(crate) path: Option<String>,
    /// Optional provider node reference.
    pub(crate) node_ref: Option<String>,
}

impl Location {
    /// Create a flat location with only ordinal grounding (no layout).
    pub(crate) fn flat(ordinal: u32) -> Self {
        Self {
            ordinal: Ordinal::new(ordinal),
            range: None,
            page: None,
            bbox: None,
            path: None,
            node_ref: None,
        }
    }
}

/// The identity-relevant inputs for deterministic chunk identity derivation.
///
/// Chunk identity derives from attachment-content identity, provider/extraction
/// identity, provider-document identity, chunker identity + configuration
/// fingerprint, canonical location, and normalized text (`ocr-chunking-
/// abstractions` spec: "Chunk identity SHALL distinguish provider
/// representations"). Renderer identity is deliberately NOT an input: rendering
/// changes SHALL NOT alter chunk identity.
#[derive(Debug, Clone)]
pub(crate) struct ChunkIdInputs<'a> {
    /// Deterministic identity of the source attachment content bytes.
    pub(crate) attachment_content_id: &'a str,
    /// Deterministic extraction identity (includes provider/processing identity).
    pub(crate) extraction_id: &'a str,
    /// Provider-document identity (distinguishes provider representations of
    /// equivalent bytes).
    pub(crate) provider_document_id: &'a str,
    /// Chunker identity + configuration fingerprint.
    pub(crate) chunker_identity: &'a ChunkerIdentity,
    /// Canonical location grounding this chunk.
    pub(crate) location: &'a Location,
    /// Normalized chunk text.
    pub(crate) normalized_text: &'a str,
}

/// The canonical, explicitly-ordered identity basis for a chunk.
///
/// Serialized with postcard (a stable, order-preserving serde wire format) and
/// hashed with SHA-256. The fixed field order makes the identity protocol
/// explicit and reviewable; postcard's stable wire format (stable since 1.0)
/// keeps the digest reproducible across processes and toolchains.
#[derive(serde::Serialize)]
struct ChunkIdBasis<'a> {
    attachment_content_id: &'a str,
    extraction_id: &'a str,
    provider_document_id: &'a str,
    chunker_id: &'a str,
    chunker_version: u32,
    config_hash: [u8; 32],
    ordinal: u32,
    range: Option<(u32, u32)>,
    page: Option<u32>,
    bbox: Option<[i32; 4]>,
    path: Option<&'a str>,
    node_ref: Option<&'a str>,
    normalized_text: &'a str,
}

/// Deterministically derive a stable chunk identity (SHA-256, hex-encoded).
///
/// The identity is domain- and version-tagged and stable across processes and
/// toolchains so idempotent reindexing over unchanged content reuses the same
/// point IDs (the std [`std::hash::Hash`] trait output is explicitly not
/// portable). Equivalent attachment bytes produced by different providers yield
/// distinct identities because provider-document, extraction, and text are
/// included. The identity basis is encoded with postcard (generic, stable serde
/// encoding of heterogeneous inputs) rather than a hand-written encoder.
pub(crate) fn derive_chunk_id(inputs: &ChunkIdInputs<'_>) -> Result<String, MaterializationError> {
    let basis = ChunkIdBasis {
        attachment_content_id: inputs.attachment_content_id,
        extraction_id: inputs.extraction_id,
        provider_document_id: inputs.provider_document_id,
        chunker_id: inputs.chunker_identity.id,
        chunker_version: inputs.chunker_identity.version,
        config_hash: *inputs.chunker_identity.config_hash.as_bytes(),
        ordinal: inputs.location.ordinal.value(),
        range: inputs.location.range.map(|r| (r.start(), r.end())),
        page: inputs.location.page.map(PageNumber::value),
        bbox: inputs.location.bbox.map(|b| [b.x0(), b.y0(), b.x1(), b.y1()]),
        path: inputs.location.path.as_deref(),
        node_ref: inputs.location.node_ref.as_deref(),
        normalized_text: inputs.normalized_text,
    };
    let encoded = postcard::to_allocvec(&basis)?;
    let mut hasher = Sha256::new();
    hasher.update(b"zotero-mcp/chunk/v1\0");
    hasher.update(&encoded);
    let digest = hasher.finalize();
    Ok(hex::encode(digest))
}

/// Error produced by an invalid [`SchemaId`].
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub(crate) enum SchemaIdError {
    /// The schema identifier was empty or whitespace-only after trimming.
    #[error("schema id must not be empty")]
    Empty,
}

/// A validated schema identifier (namespace) for chunk metadata.
///
/// Guarantees a non-empty, trimmed identifier by construction: every `SchemaId`
/// instance is created through [`SchemaId::new`], which rejects empty/
/// whitespace identifiers and trims the value, so callers and the materialization
/// boundary can rely on validity without re-checking. It is serialized
/// transparently as a JSON string; construction is always internal, so no
/// validating deserializer is needed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct SchemaId(String);

impl SchemaId {
    /// Create a validated schema id, rejecting an empty/whitespace identifier.
    pub(crate) fn new(id: impl Into<String>) -> Result<Self, SchemaIdError> {
        let trimmed = id.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(SchemaIdError::Empty);
        }
        Ok(Self(trimmed))
    }

    /// Borrow the validated schema id string.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SchemaId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A versioned, namespaced chunk-metadata envelope.
///
/// Provider- and chunker-specific metadata is preserved here as a namespaced
/// JSON-object map under a declared schema identifier. The map is eligible for
/// Qdrant payload filtering subject to collection payload-index creation and
/// configured validation limits. Metadata must never overwrite canonical
/// `IndexChunk` fields (identity, text, location, provenance, Zotero metadata).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ChunkMetadata {
    /// Validated schema identifier for this metadata namespacing.
    pub(crate) schema_id: SchemaId,
    /// Namespaced JSON-object map of provider/chunker metadata. Values must be
    /// JSON objects (not primitive scalars at the top level).
    pub(crate) values: BTreeMap<String, serde_json::Value>,
}

/// Reserved canonical keys that [`ChunkMetadata`] must never attempt to set.
pub(crate) const RESERVED_CANONICAL_KEYS: [&str; 6] =
    ["chunk_id", "text", "location", "provenance", "zotero_metadata", "metadata"];

/// Validates a [`ChunkMetadata`] envelope against the materialization boundary.
///
/// `schema_id` validity is guaranteed by the [`SchemaId`] newtype (non-empty,
/// trimmed) at construction; this rejects metadata that attempts to overwrite a
/// canonical field (reserved keys) or whose values are not JSON objects (the
/// envelope only stores object-valued namespaces).
pub(crate) fn validate_chunk_metadata(metadata: &ChunkMetadata) -> Result<(), MaterializationError> {
    for key in metadata.values.keys() {
        if RESERVED_CANONICAL_KEYS.contains(&key.as_str()) {
            return Err(MaterializationError::ReservedField(key.clone()));
        }
    }
    for (key, value) in &metadata.values {
        if !value.is_object() {
            return Err(MaterializationError::InvalidMetadata(format!("metadata value `{key}` must be a JSON object")));
        }
    }
    Ok(())
}

/// A configured Qdrant payload-index path for filterable chunk metadata.
///
/// Identifies which namespaced metadata field is indexed for payload filtering
/// together with the schema it belongs to (task 2.11 / `ocr-chunking-abstractions`
/// "configurable Qdrant payload-index paths").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PayloadIndexPath {
    /// The validated schema id of the metadata namespace being indexed.
    pub(crate) schema_id: SchemaId,
    /// The dot-delimited JSON pointer into the payload metadata (e.g.
    /// `"provider/mineru/page_span"`).
    pub(crate) path: String,
}

impl PayloadIndexPath {
    /// Construct an index path for a namespaced metadata key.
    pub(crate) fn for_key(schema_id: SchemaId, key: &str) -> Self {
        Self {
            schema_id,
            path: key.to_string(),
        }
    }
}

/// The unified materialization boundary: converts any provider's
/// [`Chunk<T>`] into a canonical [`IndexChunk`].
///
/// Validates location range, derives the deterministic chunk identity from all
/// identity-relevant inputs (via [`derive_chunk_id`]), converts the typed
/// provider-local provenance into the closed persisted union (via
/// `ChunkProvenance::into_persisted`), and preserves Zotero metadata. One
/// generic implementation covers every built-in provider because the chunk seam
/// is unified — only provenance and identity differ between providers.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Materializer;

impl Materializer {
    /// Materialize a specialized chunk into an owned canonical [`IndexChunk`].
    pub(crate) fn materialize<T: ProviderProvenance>(
        &self,
        specialized: &Chunk<T>,
        context: &MaterializationContext,
    ) -> Result<IndexChunk, MaterializationError> {
        if specialized.location.ordinal.value() > context.max_ordinal {
            return Err(MaterializationError::OutOfRange(specialized.location.ordinal.value()));
        }
        if let Some(metadata) = &specialized.metadata {
            validate_chunk_metadata(metadata)?;
        }
        let chunk_id = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: context.attachment_content_id,
            extraction_id: context.extraction_id,
            provider_document_id: context.provider_document_id,
            chunker_identity: context.chunker_identity,
            location: &specialized.location,
            normalized_text: &specialized.text,
        })?;
        Ok(IndexChunk {
            chunk_id,
            text: specialized.text.clone(),
            location: specialized.location.clone(),
            zotero_metadata: context.zotero_metadata.clone(),
            provenance: specialized.provenance.clone().into_persisted(),
            metadata: specialized.metadata.clone(),
        })
    }
}

/// Inputs the materializer needs beyond the specialized chunk itself.
#[derive(Debug, Clone)]
pub(crate) struct MaterializationContext<'a> {
    /// Deterministic identity of the source attachment content bytes.
    ///
    /// Part of the chunk-identity basis (attachment-content identity); two
    /// different providers over the same bytes must still share this value.
    pub(crate) attachment_content_id: &'a str,
    /// Deterministic extraction identity.
    pub(crate) extraction_id: &'a str,
    /// Provider-document identity (distinguishes provider representations).
    pub(crate) provider_document_id: &'a str,
    /// Chunker identity (determines the canonical chunk identity).
    pub(crate) chunker_identity: &'a ChunkerIdentity,
    /// Full Zotero metadata preserved on the resulting IndexChunk.
    pub(crate) zotero_metadata: &'a serde_json::Value,
    /// Highest valid location ordinal for this content surface (used for
    /// out-of-range validation at materialization).
    pub(crate) max_ordinal: u32,
}

/// Structured materialization error.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MaterializationError {
    /// A specialized chunk attempted to overwrite a canonical field.
    #[error("specialized chunk metadata attempts to overwrite canonical field `{0}`")]
    ReservedField(String),
    /// Metadata failed validation (namespace, shape, size, or nesting).
    #[error("chunk metadata validation failed: {0}")]
    InvalidMetadata(String),
    /// The specialized chunk's location ordinal is out of range.
    #[error("chunk location ordinal {0} is out of range")]
    OutOfRange(u32),
    /// The chunk identity basis could not be serialized for hashing.
    #[error("chunk identity encoding failed: {0}")]
    Serialization(#[from] postcard::Error),
}

/// A canonical, owned chunk record.
///
/// Every chunker output materializes into exactly one [`IndexChunk`] before
/// SQLite state, embedding, or Qdrant code consumes it. It owns the
/// deterministic chunk identity, embedding text, canonical location, Zotero
/// metadata, canonical provenance, and validated chunk metadata.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct IndexChunk {
    /// Deterministic chunk identity (derived from attachment-content identity,
    /// extraction identity, chunker identity/config, canonical location, and
    /// normalized text).
    pub(crate) chunk_id: String,
    /// Embedding text (the normalized text used for vectorization).
    pub(crate) text: String,
    /// Canonical location grounding this chunk in the source content.
    pub(crate) location: Location,
    /// Full Zotero metadata preserved on the chunk.
    pub(crate) zotero_metadata: serde_json::Value,
    /// Canonical nested provenance (content + extraction + closed provider
    /// union), the concrete invalidation/synchronization contract.
    pub(crate) provenance: CanonicalProvenance,
    /// Validated namespaced chunk metadata.
    pub(crate) metadata: Option<ChunkMetadata>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::provenance::{
        CanonicalProvenance, ContentProvenance, ExtractionProvenance, PersistedProviderProvenance, SourceTier,
    };

    #[test]
    fn location_flat_has_no_layout() {
        let loc = Location::flat(3);
        assert_eq!(loc.ordinal.value(), 3);
        assert!(loc.page.is_none() && loc.bbox.is_none() && loc.range.is_none());
    }

    #[test]
    fn text_range_enforces_start_at_or_before_end() {
        assert!(TextRange::try_new(2, 2).is_ok(), "empty [a,a) range is valid");
        assert!(TextRange::try_new(2, 5).is_ok());
        assert!(matches!(
            TextRange::try_new(5, 2),
            Err(RangeError::StartAfterEnd {
                start: 5,
                end: 2
            })
        ));
    }

    #[test]
    fn text_range_roundtrips_through_json() {
        let range = TextRange::try_new(10, 25).unwrap();
        let json = serde_json::to_string(&range).unwrap();
        assert_eq!(json, r#"{"start":10,"end":25}"#);
        let back: TextRange = serde_json::from_str(&json).unwrap();
        assert_eq!(back, range);
        // Invalid range is rejected on deserialization too.
        assert!(serde_json::from_str::<TextRange>(r#"{"start":9,"end":3}"#).is_err());
    }

    #[test]
    fn page_number_rejects_zero() {
        assert!(PageNumber::try_new(0).is_err());
        assert!(PageNumber::try_new(1).is_ok());
        let json = serde_json::to_string(&PageNumber::try_new(3).unwrap()).unwrap();
        assert_eq!(json, "3");
        assert!(serde_json::from_str::<PageNumber>("0").is_err());
    }

    #[test]
    fn config_hash_is_deterministic_and_hex_roundtrips() {
        let a = ConfigHash::from_canonical(b"cfg");
        let b = ConfigHash::from_canonical(b"cfg");
        let c = ConfigHash::from_canonical(b"other");
        assert_eq!(a, b, "same config hashes identically");
        assert_ne!(a, c, "different config hashes differently");
        // Serialized as a lowercase 64-char hex string and round-trips.
        let hex = serde_json::to_string(&a).unwrap();
        assert_eq!(hex.len(), 66, "quoted 64-hex string");
        let back: ConfigHash = serde_json::from_str(&hex).unwrap();
        assert_eq!(back, a);
        assert!(a.to_string().chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn materialization_rejects_reserved_metadata_key() {
        // Metadata that attempts to overwrite a canonical field must be rejected
        // at the materialization boundary.
        let mut values = BTreeMap::new();
        values.insert("chunk_id".to_string(), serde_json::json!({ "x": 1 }));
        let md = ChunkMetadata {
            schema_id: SchemaId::new("mineru").unwrap(),
            values,
        };
        assert!(matches!(validate_chunk_metadata(&md), Err(MaterializationError::ReservedField(f)) if f == "chunk_id"));
    }

    #[test]
    fn materialization_rejects_non_object_metadata_value() {
        let mut values = BTreeMap::new();
        values.insert("kind".to_string(), serde_json::json!("text"));
        let md = ChunkMetadata {
            schema_id: SchemaId::new("mineru").unwrap(),
            values,
        };
        assert!(matches!(validate_chunk_metadata(&md), Err(MaterializationError::InvalidMetadata(_))));
    }

    #[test]
    fn schema_id_newtype_enforces_validity_on_construction() {
        // Empty / whitespace-only identifiers are rejected at construction.
        assert!(matches!(SchemaId::new(""), Err(SchemaIdError::Empty)));
        assert!(matches!(SchemaId::new("   "), Err(SchemaIdError::Empty)));
        // Valid identifiers are trimmed and retained.
        let id = SchemaId::new("  mineru/layout  ").unwrap();
        assert_eq!(id.as_str(), "mineru/layout");
        // Serializes transparently as the JSON string.
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"mineru/layout\"");
    }

    #[test]
    fn payload_index_path_for_key_formats_path() {
        let p = PayloadIndexPath::for_key(SchemaId::new("mineru/layout").unwrap(), "page_span");
        assert_eq!(p.schema_id.as_str(), "mineru/layout");
        assert_eq!(p.path, "page_span");
    }

    #[test]
    fn derive_chunk_id_is_stable_and_provider_distinct() {
        // Same inputs -> same id (idempotent reindexing reuses point IDs);
        // differing provider representation or text -> distinct id. String
        // literals are `'static`, so all chunk-id inputs unify on one lifetime.
        let identity = ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let loc = Location::flat(0);
        let inputs = |provider_doc: &'static str, text: &'static str| ChunkIdInputs {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: provider_doc,
            chunker_identity: &identity,
            location: &loc,
            normalized_text: text,
        };
        let a = derive_chunk_id(&inputs("mineru-doc-1", "hello")).unwrap();
        let b = derive_chunk_id(&inputs("mineru-doc-1", "hello")).unwrap();
        assert_eq!(a, b, "identical inputs must produce a stable id");
        // Different provider representation of the same bytes -> distinct id.
        assert_ne!(a, derive_chunk_id(&inputs("zotero-doc-1", "hello")).unwrap());
        // Different normalized text -> distinct id.
        assert_ne!(a, derive_chunk_id(&inputs("mineru-doc-1", "world")).unwrap());
    }

    #[test]
    fn materializer_converts_chunk_to_index_chunk_with_derived_id() {
        // End-to-end materialization: Chunk<T> -> IndexChunk with derived
        // identity and persisted provenance.
        let identity = ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let cp = crate::semantic::extraction::mineru::MineruProvenance {
            kind: Some("text".to_string()),
        };
        let sc = Chunk {
            text: "hello".to_string(),
            location: Location::flat(0),
            provenance: crate::semantic::provenance::ChunkProvenance {
                content: ContentProvenance {
                    item_key: "I".to_string(),
                    attachment_key: None,
                    source_version: None,
                    source_tier: SourceTier::RichProvider,
                },
                extraction: ExtractionProvenance {
                    provider_kind: "mineru".to_string(),
                    processing_identity: "p".to_string(),
                    parser_schema: "s".to_string(),
                },
                provider: cp.clone(),
            },
            metadata: None,
        };
        let zotero = serde_json::json!({ "key": "I" });
        let context = MaterializationContext {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "mineru-doc-1",
            chunker_identity: &identity,
            zotero_metadata: &zotero,
            max_ordinal: 5,
        };
        let ic = Materializer.materialize(&sc, &context).unwrap();
        assert_eq!(ic.zotero_metadata, zotero);
        assert_eq!(ic.provenance.provider, PersistedProviderProvenance::Mineru(cp));
        // Identity is derived deterministically, not an arbitrary input string.
        assert_eq!(
            ic.chunk_id,
            derive_chunk_id(&ChunkIdInputs {
                attachment_content_id: "att-1",
                extraction_id: "ext-1",
                provider_document_id: "mineru-doc-1",
                chunker_identity: &identity,
                location: &sc.location,
                normalized_text: &sc.text,
            })
            .unwrap()
        );
    }

    #[test]
    fn materializer_rejects_out_of_range_ordinal() {
        let identity = ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let sc = Chunk {
            text: "x".to_string(),
            location: Location::flat(10),
            provenance: crate::semantic::provenance::ChunkProvenance {
                content: ContentProvenance {
                    item_key: "I".to_string(),
                    attachment_key: None,
                    source_version: None,
                    source_tier: SourceTier::RichProvider,
                },
                extraction: ExtractionProvenance {
                    provider_kind: "mineru".to_string(),
                    processing_identity: "p".to_string(),
                    parser_schema: "s".to_string(),
                },
                provider: crate::semantic::extraction::mineru::MineruProvenance {
                    kind: None,
                },
            },
            metadata: None,
        };
        let zotero = serde_json::Value::Null;
        let context = MaterializationContext {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "doc",
            chunker_identity: &identity,
            zotero_metadata: &zotero,
            max_ordinal: 3,
        };
        assert!(matches!(Materializer.materialize(&sc, &context), Err(MaterializationError::OutOfRange(10))));
    }

    #[test]
    fn index_chunk_carries_canonical_provenance_not_opaque_json() {
        // IndexChunk.provenance is the concrete canonical provenance type, not
        // an untagged JSON blob (task 2.3/2.10). A canonical provenance value
        // round-trips through IndexChunk serde unchanged.
        let cp = CanonicalProvenance {
            content: ContentProvenance {
                item_key: "ITEM".to_string(),
                attachment_key: None,
                source_version: None,
                source_tier: SourceTier::RichProvider,
            },
            extraction: ExtractionProvenance {
                provider_kind: "mineru".to_string(),
                processing_identity: "p".to_string(),
                parser_schema: "s".to_string(),
            },
            provider: PersistedProviderProvenance::Mineru(crate::semantic::extraction::mineru::MineruProvenance {
                kind: None,
            }),
        };
        let chunk = IndexChunk {
            chunk_id: "chunk-1".to_string(),
            text: "hello".to_string(),
            location: Location::flat(0),
            zotero_metadata: serde_json::Value::Null,
            provenance: cp.clone(),
            metadata: None,
        };
        let json = serde_json::to_string(&chunk).unwrap();
        let back: IndexChunk = serde_json::from_str(&json).unwrap();
        assert_eq!(back.provenance, cp);
    }

    #[test]
    fn materializer_rejects_invalid_metadata_end_to_end() {
        // The materializer validates a chunk's metadata before producing an
        // IndexChunk, so a reserved key is rejected through the actual path
        // (task 4.4 materialization boundary), not just the helper.
        let identity = ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let mut values = BTreeMap::new();
        values.insert("chunk_id".to_string(), serde_json::json!({ "x": 1 }));
        let sc = Chunk {
            text: "x".to_string(),
            location: Location::flat(0),
            provenance: crate::semantic::provenance::ChunkProvenance {
                content: ContentProvenance {
                    item_key: "I".to_string(),
                    attachment_key: None,
                    source_version: None,
                    source_tier: SourceTier::RichProvider,
                },
                extraction: ExtractionProvenance {
                    provider_kind: "mineru".to_string(),
                    processing_identity: "p".to_string(),
                    parser_schema: "s".to_string(),
                },
                provider: crate::semantic::extraction::mineru::MineruProvenance {
                    kind: None,
                },
            },
            metadata: Some(ChunkMetadata {
                schema_id: SchemaId::new("mineru").unwrap(),
                values,
            }),
        };
        let zotero = serde_json::Value::Null;
        let context = MaterializationContext {
            attachment_content_id: "att-1",
            extraction_id: "ext-1",
            provider_document_id: "doc",
            chunker_identity: &identity,
            zotero_metadata: &zotero,
            max_ordinal: 3,
        };
        assert!(matches!(
            Materializer.materialize(&sc, &context),
            Err(MaterializationError::ReservedField(f)) if f == "chunk_id"
        ));
    }

    #[test]
    fn derive_chunk_id_distinguishes_semantic_location_enrichment() {
        // Semantic path / node-ref enrichment is part of canonical location and
        // therefore part of chunk identity.
        let identity = ChunkerIdentity {
            id: "mineru-layout",
            version: 1,
            config_hash: ConfigHash::from_canonical(b"cfg"),
        };
        let mut l1 = Location::flat(0);
        l1.path = Some("a/b".to_string());
        let mut l2 = Location::flat(0);
        l2.path = Some("a/c".to_string());
        let id1 = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: "att",
            extraction_id: "ext",
            provider_document_id: "doc",
            chunker_identity: &identity,
            location: &l1,
            normalized_text: "hello",
        })
        .unwrap();
        let id2 = derive_chunk_id(&ChunkIdInputs {
            attachment_content_id: "att",
            extraction_id: "ext",
            provider_document_id: "doc",
            chunker_identity: &identity,
            location: &l2,
            normalized_text: "hello",
        })
        .unwrap();
        assert_ne!(id1, id2);
    }
}
