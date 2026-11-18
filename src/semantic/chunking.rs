//! Common semantic chunk contracts.
//!
//! This is the single shared chunk-contract module required by
//! `ocr-chunking-abstractions`/spec.md ("Shared chunk contracts SHALL be
//! separate from provider-specific implementations"): it owns the shared
//! [`Chunker`] trait, the chunker identity/configuration fingerprint, and the
//! canonical grounding value types (character range, bounding box). Provider
//! chunkers live inside their provider submodule and emit provider-owned
//! specialized chunks; each provider converts its own output through the
//! payload-part materialization boundary ([`crate::semantic::payload`]) and
//! [`crate::semantic::point_identity`] — there is deliberately no shared
//! cross-provider durable payload record and no content/location-derived
//! chunk ID at the durable boundary.
//!
//! V1 does NOT define a shared provider-neutral `Document` (see spec: "V1
//! SHALL NOT require a provider-neutral Document projection"). Each
//! ContentProvider owns its concrete document and chunker; generic code here
//! consumes only the canonical contracts below.

use std::fmt;

use sha2::{Digest, Sha256};

/// A deterministic hash of a chunker's configuration.
///
/// Config identity is a fixed 256-bit hash (SHA-256), not an opaque string or
/// UUID, so it is stable across processes and toolchains, cheap to compare, and
/// immune to formatting/encoding ambiguity. It is computed from a versioned
/// canonical encoding of the configuration, so semantically equal
/// configurations hash identically. Serialized as a lowercase hex string via
/// `hex::serde`.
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
    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ConfigHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

/// Error produced by an invalid [`TextRange`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) struct TextRange {
    start: u32,
    end: u32,
}

/// Raw, unvalidated deserialization shape for [`TextRange`].
#[derive(serde::Deserialize)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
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

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn start(self) -> u32 {
        self.start
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn end(self) -> u32 {
        self.end
    }
}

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
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn new(points: [i32; 4]) -> Self {
        Self(points)
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn x0(self) -> i32 {
        self.0[0]
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn y0(self) -> i32 {
        self.0[1]
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn x1(self) -> i32 {
        self.0[2]
    }

    #[expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)")]
    pub(crate) fn y1(self) -> i32 {
        self.0[3]
    }

    /// The `[x0, y0, x1, y1]` coordinates as a JSON-ready array.
    pub(crate) fn coordinates(self) -> [i32; 4] {
        self.0
    }
}

/// Stable identity / version / configuration hash of a chunker.
///
/// Used to build deterministic point identities and cache keys. The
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
/// required to be object-safe. The output type is provider-owned: it may
/// retain provider-specific chunk information, and each provider converts its
/// own outputs through the payload-part and point-identity boundaries.
pub(crate) trait Chunker {
    /// The typed input this chunker accepts, borrowed via a GAT lifetime.
    type Input<'a>;
    /// The specialized (provider-owned) chunk type this chunker emits.
    type Output: Sized;

    /// Stable identity, version, and configuration fingerprint.
    fn identity(&self) -> ChunkerIdentity;

    /// Chunk a provider document into specialized chunks.
    ///
    /// Implementations borrow their input (`Self::Input<'a>`) and produce owned
    /// `Output` chunks.
    fn chunk<'a>(&self, input: Self::Input<'a>) -> Vec<Self::Output>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_range_enforces_start_at_or_before_end() {
        assert!(TextRange::try_new(2, 2).is_ok(), "empty [a,a) range is valid");
        assert!(TextRange::try_new(2, 5).is_ok());
        assert!(matches!(
            TextRange::try_new(5, 2),
            Err(RangeError::StartAfterEnd {
                start: 5,
                end: 2,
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
    fn bbox_requires_exactly_four_coordinates() {
        let four = [0i64, 0, 10, 10];
        let three = [0i64, 0, 10];
        let clamping = [0i64, 0, i64::MAX, 10];
        assert!(BBox::try_from(&four[..]).is_ok());
        assert!(matches!(BBox::try_from(&three[..]), Err(BBoxLength(3))));
        // Out-of-range coordinates clamp rather than fail.
        let clamped = BBox::try_from(&clamping[..]).unwrap();
        assert_eq!(clamped.x1(), i32::MAX);
        assert_eq!(clamped.coordinates(), [0, 0, i32::MAX, 10]);
    }
}
