//! Document-extraction integration boundary.
//!
//! This module renames the original `ocr` concern to `semantic::extraction`
//! (task 1.2). It owns:
//!
//! - [`ExtractionResult`] — the concrete, provider-normalized outcome of an
//!   extraction run: an extraction identity, a reference to a lossless
//!   [`ProviderArtifactBundle`], and a concrete provider document.
//! - [`ProviderArtifactBundle`] — the shared retention/retrieval trait that
//!   storage uses to rehydrate cached provider artifacts without understanding
//!   provider-native types.
//!
//! Providers (currently only MinerU) live below [`mineru`] and implement these
//! contracts. This module must not depend on document, chunking, storage,
//! Qdrant, or MCP internals.
//!
//! Sync and async transport flows normalize to the same [`ExtractionResult`]
//! and provider-document domain types (see `design.md` "Extraction transport
//! abstraction supports sync and async MinerU flows").

#![expect(dead_code, reason = "Phase-1 semantic extraction contracts consumed by later pipeline phases")]

pub(crate) mod mineru;
pub(crate) mod text_only;

use std::fmt;

/// Identifies a single extraction run deterministically.
///
/// The identity must capture the provider/processing identity that produced the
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

/// The normalized outcome of an extraction run, generic over the concrete
/// provider document type.
///
/// A generic (single) struct is the shared data contract across sync and async
/// flows: both transport modes produce an `ExtractionResult<D>` carrying the
/// same kind of concrete provider document `D` (e.g. `MineruDocument`). This
/// keeps provider-typed documents connected to their extraction run while
/// staying a single concrete cross-layer contract rather than a trait.
///
/// Not `Clone`: the wrapped [`ProviderArtifactBundle`] is a trait object and is
/// intentionally not clonable; extraction results are owned-and-moved by the
/// orchestration flow.
#[derive(Debug)]
pub(crate) struct ExtractionResult<D> {
    /// Deterministic identity of this extraction run.
    pub(crate) id: ExtractionId,
    /// Reference to the lossless provider artifact bundle (owned by the caller
    /// or cache).
    pub(crate) bundle: Box<dyn ProviderArtifactBundle>,
    /// Concrete provider document (provider-typed, e.g. `MineruDocument`).
    pub(crate) document: D,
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
    fn extraction_result_carries_concrete_fields() {
        let bundle = TestBundle {
            data: b"{}".to_vec(),
        };
        let result = ExtractionResult {
            id: ExtractionId::new("ext-1"),
            bundle: Box::new(bundle),
            document: "provider-doc".to_string(),
        };
        assert_eq!(result.id.as_str(), "ext-1");
        assert_eq!(result.bundle.identity(), "test-bundle");
        assert_eq!(result.bundle.manifest(), vec!["body.json"]);
        assert_eq!(result.bundle.artifact("body.json"), Some(b"{}".as_slice()));
        assert_eq!(result.bundle.artifact("missing"), None);
        assert_eq!(result.document, "provider-doc");
    }
}
