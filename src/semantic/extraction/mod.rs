//! Document-extraction integration boundary.
//!
//! This module renames the original `ocr` concern to `semantic::extraction`
//! (task 1.2). It owns:
//!
//! - [`ExtractionBackend`] — the bundle-first runtime behavior seam that
//!   accepts a source input (`&Path`) and returns an extraction identity with a
//!   lossless [`ProviderArtifactBundle`]. It does NOT return a parsed provider
//!   document (task 5.1).
//! - [`ExtractionResult`] — the non-generic, provider-normalized outcome of an
//!   extraction run: an extraction identity and a reference to a lossless
//!   [`ProviderArtifactBundle`].
//! - [`ProviderArtifactBundle`] — the shared retention/retrieval trait that
//!   storage uses to rehydrate cached provider artifacts without understanding
//!   provider-native types.
//!
//! Providers (currently only MinerU) live below [`mineru`] and implement these
//! contracts. Provider-local code derives its concrete document deterministically
//! from the retained bundle before chunking (not from the backend).
//!
//! The seam is deliberately provider-agnostic: [`ExtractionBackend`] takes only
//! a source path and returns an extraction identity + bundle. Extractor
//! configuration and provider-specific failure types live on each provider (e.g.
//! [`mineru::cli::MineruCliError`]); the shared seam boxes provider errors so a
//! consumer sees a uniform `Box<dyn Error>`. This module must not depend on
//! document, chunking, storage, Qdrant, or MCP internals.

#![expect(dead_code, reason = "Phase-1 semantic extraction contracts consumed by later pipeline phases")]

pub(crate) mod mineru;
pub(crate) mod text_only;

use std::fmt;
use std::path::Path;

/// Identifies a single extraction run deterministically.
///
/// The identity captures the provider/processing identity that produced the
/// extraction so cache invalidations and provenance can distinguish outputs from
/// different providers or parsing options over identical source bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtractionId(pub(crate) String);

impl ExtractionId {
    /// Create an extraction id from its canonical string form.
    pub(crate) fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Borrow the underlying id string.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ExtractionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The bundle-first extraction backend runtime seam (task 5.1).
///
/// A backend accepts a source input path and returns an extraction identity
/// plus a lossless provider artifact bundle. It deliberately does NOT return a
/// parsed provider document: provider-local code derives its concrete document
/// deterministically from the retained bundle.
///
/// The request is intentionally minimal: the shared seam is `source` input in
/// and an extraction identity + bundle out. Extractor configuration (ordered CLI
/// tokens, execution timeout, provider-specific options) lives on the extractor
/// itself (its config), NOT in the request — the receiver gets only what it
/// needs to execute, and Zotero item/attachment identity is handled upward in
/// the call graph.
///
/// Errors are provider-specific, so the seam boxes them as
/// `Box<dyn std::error::Error + Send + Sync>` and provider code returns its own
/// typed error type. This is a runtime behavior seam; implementations are
/// `Send + Sync` so a backend value can be shared across async contexts.
pub(crate) trait ExtractionBackend: fmt::Debug + Send + Sync {
    /// Extract structured content from the source input, returning the
    /// extraction identity and the lossless artifact bundle.
    ///
    /// Implementations own a private temporary workspace for the run and must
    /// terminate and reap any launched child on cancellation or a configured
    /// execution timeout so no orphan process remains.
    fn extract(
        &self,
        source: &Path,
    ) -> impl std::future::Future<Output = Result<ExtractionResult, Box<dyn std::error::Error + Send + Sync>>> + Send;
}

/// The non-generic, bundle-first outcome of an extraction run.
///
/// Unlike the superseded `ExtractionResult<D>`, this carries no parsed provider
/// document (task 5.1): the complete bundle is the durable extraction result,
/// and provider-native parsing happens locally from the retained bundle.
///
/// Not `Clone`: the wrapped [`ProviderArtifactBundle`] is a trait object and is
/// intentionally not clonable; extraction results are owned-and-moved by the
/// orchestration flow.
#[derive(Debug)]
pub(crate) struct ExtractionResult {
    /// Deterministic identity of this extraction run.
    pub(crate) id: ExtractionId,
    /// Reference to the lossless provider artifact bundle.
    pub(crate) bundle: Box<dyn ProviderArtifactBundle>,
}

/// A stable identity and manifest/entry retrieval contract for a lossless
/// provider artifact bundle.
///
/// This is a runtime-behavior seam used by storage to retain and rehydrate
/// provider artifacts without deserializing provider-native types. Providers
/// implement it in their own submodule; the generic storage helpers operate
/// over `impl ProviderArtifactBundle` and never match on provider-native types.
///
/// This trait is intended to be used as a trait object (`dyn
/// ProviderArtifactBundle`) by storage dispatch and is therefore object-safe by
/// design. It extends [`std::fmt::Debug`] so trait objects remain inspectable
/// during debugging.
pub(crate) trait ProviderArtifactBundle: std::fmt::Debug {
    /// Stable identity of this artifact bundle (used as the cache key).
    fn identity(&self) -> &str;

    /// Named artifacts actually contained in this bundle, in canonical order.
    ///
    /// Implementations MUST return the real artifact names present (not a
    /// static superset), so cache rehydration and manifest consumers see
    /// exactly what the bundle holds.
    fn manifest(&self) -> Vec<String>;

    /// Retrieve a named artifact's byte content, or `None` if absent.
    fn artifact(&self, name: &str) -> Option<&[u8]>;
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
pub(crate) enum ArtifactNameError {
    #[error("artifact name must not be empty")]
    Empty,
    #[error("artifact name must not be absolute: {0:?}")]
    Absolute(String),
    #[error("artifact name must not contain NUL: {0:?}")]
    Nul(String),
    #[error("artifact name must not contain a backslash (POSIX-only names): {0:?}")]
    Backslash(String),
    #[error("artifact name must not contain `:` (platform drive prefixes and stream separators): {0:?}")]
    Colon(String),
    #[error("artifact name must not traverse parent directories: {0:?}")]
    ParentTraversal(String),
    #[error("artifact name must not contain empty path components: {0:?}")]
    EmptyComponent(String),
    #[error("artifact name must not contain `.` components: {0:?}")]
    DotComponent(String),
}

/// Validates a retained artifact name as a safe normalized relative POSIX
/// path (`ocr-cache-key-invalidation`: "Artifact names SHALL be safe
/// normalized relative paths").
///
/// Rejects empty names, absolute paths, parent traversal, any `:` byte
/// (platform drive prefixes like `C:file` and Windows stream separators like
/// `file.txt:stream`), NUL, backslashes (a second path separator would make
/// the normalized form platform-dependent), empty path components, and `.`
/// components. Duplicate-name detection is the caller's responsibility — it
/// owns the name set.
pub(crate) fn validate_artifact_name(name: &str) -> Result<(), ArtifactNameError> {
    if name.is_empty() {
        return Err(ArtifactNameError::Empty);
    }
    if name.starts_with('/') {
        return Err(ArtifactNameError::Absolute(name.to_owned()));
    }
    if name.contains('\0') {
        return Err(ArtifactNameError::Nul(name.to_owned()));
    }
    if name.contains('\\') {
        return Err(ArtifactNameError::Backslash(name.to_owned()));
    }
    if name.contains(':') {
        return Err(ArtifactNameError::Colon(name.to_owned()));
    }
    for component in name.split('/') {
        if component.is_empty() {
            return Err(ArtifactNameError::EmptyComponent(name.to_owned()));
        }
        if component == "." {
            return Err(ArtifactNameError::DotComponent(name.to_owned()));
        }
        if component == ".." {
            return Err(ArtifactNameError::ParentTraversal(name.to_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal test bundle double for the retention trait.
    #[derive(Debug)]
    struct TestBundle {
        data: Vec<u8>,
    }

    impl ProviderArtifactBundle for TestBundle {
        fn identity(&self) -> &str {
            "test-bundle"
        }
        fn manifest(&self) -> Vec<String> {
            vec!["body.json".to_string()]
        }
        fn artifact(&self, name: &str) -> Option<&[u8]> {
            (name == "body.json").then_some(self.data.as_slice())
        }
    }

    #[test]
    fn extraction_result_carries_identity_and_bundle_without_document() {
        let bundle = TestBundle {
            data: b"{}".to_vec(),
        };
        let result = ExtractionResult {
            id: ExtractionId::new("ext-1"),
            bundle: Box::new(bundle),
        };
        assert_eq!(result.id.as_str(), "ext-1");
        assert_eq!(result.bundle.identity(), "test-bundle");
        assert_eq!(result.bundle.manifest(), vec!["body.json"]);
        assert_eq!(result.bundle.artifact("body.json"), Some(b"{}".as_slice()));
        assert_eq!(result.bundle.artifact("missing"), None);
    }

    #[test]
    fn artifact_names_reject_unsafe_forms() {
        for bad in [
            "",
            "/absolute.md",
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
            assert!(validate_artifact_name(bad).is_err(), "expected `{bad:?}` to be rejected");
        }
        for good in ["paper.md", "paper_content_list_v2.json", "nested/dir/image.png", "a"] {
            assert!(validate_artifact_name(good).is_ok(), "expected `{good}` to be accepted");
        }
    }
}
