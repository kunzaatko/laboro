//! Document-extraction integration boundary.
//!
//! Owns the process-boundary [`ExtractionInput`], canonical identity encoding,
//! and safe artifact-name validation. The
//! concrete provider (MinerU) lives below [`mineru`].

pub(crate) mod mineru;

use std::fmt;
use std::path::PathBuf;
use std::pin::Pin;

/// A bounded-lifetime input for one extraction execution.
///
/// This remains a process-boundary input contract: it carries either an
/// already-resolved local path or a stream of source bytes, not a document or
/// SDK/provider-neutral attachment model.
pub(crate) enum ExtractionInput {
    /// An existing local source path which the provider must privately stage.
    LocalPath(PathBuf),
    /// Source bytes streamed into the provider's execution workspace.
    ByteStream {
        /// Original source filename, preserved for the extractor.
        filename: String,
        /// The byte stream; it is consumed exactly once and is not clonable.
        stream: ExtractionByteStream,
    },
}

/// A one-shot stream of source byte chunks with source-chain-preserving errors.
pub(crate) type ExtractionByteStream =
    Pin<Box<dyn futures::Stream<Item = Result<bytes::Bytes, Box<dyn std::error::Error + Send + Sync>>> + Send>>;

impl fmt::Debug for ExtractionInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LocalPath(path) => f.debug_tuple("LocalPath").field(path).finish(),
            Self::ByteStream {
                filename,
                ..
            } => f.debug_struct("ByteStream").field("filename", filename).finish_non_exhaustive(),
        }
    }
}

// =========================================================================
// Canonical identity encoding + safe artifact names
// =========================================================================

/// A field exceeded the `u32` length-prefix bound of a canonical identity
/// encoding. Checked, never saturated: canonical encodings fail loudly rather
/// than alias two different field lengths.
#[derive(Debug, thiserror::Error)]
#[error("identity encoding field `{field}` exceeds the u32 length prefix at {len} bytes")]
pub(crate) struct LengthPrefixError {
    pub(crate) field: &'static str,
    pub(crate) len: usize,
}

/// Hash one length-prefixed field into the hasher using the canonical
/// encoding: `u32` big-endian byte length followed by the raw bytes.
///
/// `ocr-cache-key-invalidation` fixes this encoding for every retained
/// argument token ("byte-for-byte in original order as a UTF-8 string with
/// unsigned 32-bit big-endian byte length"); the same prefix discipline is
/// applied to every other hashed identity field so equal inputs hash equally
/// and distinct inputs cannot alias through a length ambiguity.
pub(crate) fn hash_u32_prefixed(
    hasher: &mut sha2::Sha256,
    field: &'static str,
    bytes: &[u8],
) -> Result<(), LengthPrefixError> {
    use sha2::Digest;

    let len = u32::try_from(bytes.len()).map_err(|_| LengthPrefixError {
        field,
        len: bytes.len(),
    })?;
    hasher.update(len.to_be_bytes());
    hasher.update(bytes);
    Ok(())
}

/// A retained artifact name failed the safe-name contract.
#[derive(Debug, thiserror::Error)]
#[error("unsafe artifact name: {0:?}")]
pub(crate) struct UnsafeArtifactName(pub(crate) String);

/// A retained artifact name: a safe normalized relative POSIX path
/// (`ocr-cache-key-invalidation`: "Artifact names SHALL be safe normalized
/// relative paths").
///
/// Parsed once at construction, so holders never re-validate. Rejects empty
/// names, absolute paths, any `:` (platform drive prefixes like `C:file` and
/// Windows stream separators like `file.txt:stream`), NUL, backslashes (a second
/// path separator would make the normalized form platform-dependent), and any
/// `/`-separated component that is empty, `.` or `..`. Duplicate-name detection
/// is the caller's responsibility — it owns the name set.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ArtifactName(String);

impl ArtifactName {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ArtifactName {
    type Error = UnsafeArtifactName;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        let unsafe_char = name.contains(['\0', '\\', ':']);
        if unsafe_char || name.split('/').any(|component| matches!(component, "" | "." | "..")) {
            return Err(UnsafeArtifactName(name));
        }
        Ok(Self(name))
    }
}

impl TryFrom<&str> for ArtifactName {
    type Error = UnsafeArtifactName;

    fn try_from(name: &str) -> Result<Self, Self::Error> {
        name.to_owned().try_into()
    }
}

/// Lets `BTreeMap<ArtifactName, _>` be queried by `&str`; consistent with the
/// derived `Eq`/`Ord`/`Hash`, which are those of the inner string.
impl std::borrow::Borrow<str> for ArtifactName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ArtifactName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
impl PartialEq<&str> for ArtifactName {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

/// Test helper: a parsed artifact name from a known-good literal.
#[cfg(test)]
pub(crate) fn artifact_name(name: &str) -> ArtifactName {
    ArtifactName::try_from(name).expect("test artifact name is safe")
}

/// Test helper: a named-artifact map from known-good literals.
#[cfg(test)]
pub(crate) fn artifact_map(entries: &[(&str, &[u8])]) -> std::collections::BTreeMap<ArtifactName, Vec<u8>> {
    entries.iter().map(|(name, bytes)| (artifact_name(name), bytes.to_vec())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_names_reject_unsafe_forms() {
        for bad in [
            "",
            "/absolute.md",
            ".",
            "..",
            "../escape.txt",
            "a/../../b",
            "C:file",
            "C:/file",
            "nested/C:/file",
            "file.txt:stream",
            "back\\slash",
            "nul\0byte",
            "trailing/",
            "double//slash",
            "dot/./component",
        ] {
            assert!(ArtifactName::try_from(bad).is_err(), "expected `{bad:?}` to be rejected");
        }
        for good in ["paper.md", "paper_content_list_v2.json", "nested/dir/image.png", "a"] {
            assert!(ArtifactName::try_from(good).is_ok(), "expected `{good}` to be accepted");
        }
    }

    #[test]
    fn extraction_input_debug_does_not_expose_stream_contents() {
        let input = ExtractionInput::ByteStream {
            filename: "paper.pdf".to_string(),
            stream: Box::pin(futures::stream::iter([Ok(bytes::Bytes::from_static(b"secret bytes"))])),
        };
        let debug = format!("{input:?}");
        assert!(debug.contains("paper.pdf"));
        assert!(!debug.contains("secret bytes"));
        assert!(!debug.contains("stream:"), "stream internals are omitted");
    }
}
