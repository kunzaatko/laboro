//! Provider-agnostic retention and retrieval contracts (task 2.4).
//!
//! This module owns the shared retention/retrieval seams that storage and
//! caching use without understanding provider-native types. It is synchronous
//! by design: it sits in the domain core and never touches async HTTP or
//! process supervision.
//!
//! The generic helpers operate over [`ProviderArtifactBundle`] (satisfying the
//! `RetainableArtifactBundle` requirement of `ocr-chunking-abstractions`) and
//! never match on provider-native document types. Provider dispatch is
//! enum-driven: [`ProviderId`] is the closed set of built-in providers, and
//! storage owns routing a [`ProviderId`] to the provider-owned
//! [`BundleRehydrator`] that reconstructs a bundle without exposing its
//! internals to other storage code.

#![expect(dead_code, reason = "Phase-3 retention contracts consumed by caching and pipeline code")]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::provider::ProviderId;

/// Retention routing for provider artifact bundles.
///
/// Rehydration is enum-driven: [`ProviderId`] is the closed set of built-in
/// provider identities, and storage owns routing a [`ProviderId`] to the
/// provider-owned rehydrator that reconstitutes its bundle. This mirrors the
/// deliberate `PersistedProviderProvenance` union: generic storage enumerates
/// its built-in providers to route rehydration.
/// A provider-owned rehydrator that reconstructs a [`ProviderArtifactBundle`]
/// from stored raw named artifacts for a given provider kind.
///
/// Providers implement this in their own submodule and register it with storage
/// so dispatch never needs provider-native types to flow through generic code.
pub(crate) trait BundleRehydrator {
    /// Reconstruct a lossless artifact bundle from a set of named raw artifact
    /// byte blobs.
    fn rehydrate(
        &self,
        identity: &str,
        artifacts: BTreeMap<String, Vec<u8>>,
    ) -> RouteResult<Box<dyn ProviderArtifactBundle>>;

    /// Validate a set of named artifacts as a complete, well-formed bundle of
    /// this provider's kind (`ocr-cache-key-invalidation`: "Provider parsing
    /// SHALL validate reusable artifact bundles").
    ///
    /// Cache publication and cache reuse call this before a bundle is
    /// finalized or served; providers enforce their required-artifact rules
    /// without exposing provider-native types to generic storage code.
    fn validate(&self, artifacts: &BTreeMap<String, Vec<u8>>) -> RouteResult<()>;
}

/// Result type used by retention/retrieval routes.
pub(crate) type RouteResult<T> = Result<T, StorageError>;

/// Summary of what a retention run stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetentionReceipt {
    /// The stable bundle identity (cache key) that artifacts were stored under.
    pub(crate) identity: String,
    /// The named artifacts of the retained bundle. When `reused` is true
    /// these are the candidate bundle's names — the retained first-writer
    /// entry may hold a different (valid) manifest, and nothing was written
    /// by the reusing call.
    pub(crate) stored: Vec<String>,
    /// Whether an already valid entry was reused instead of newly written
    /// (no-clobber publication: a valid winner is never overwritten).
    pub(crate) reused: bool,
}

/// Structured retention/storage failure.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StorageError {
    /// A rehydration route did not recognize the provider kind.
    #[error("no rehydration route registered for provider kind `{0}`")]
    NoRoute(String),
    /// A rehydration route could not reconstruct its bundle from stored bytes.
    #[error("rehydration failed for provider kind `{0}`: {1}")]
    Rehydrate(String, String),
    /// A ZIP archive operation failed.
    #[error("zip archive error: {0}")]
    Zip(String),
    /// An I/O failure while persisting or reading raw artifacts.
    #[error("storage I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// A cache entry failed validation (unsafe names, CRC, duplicates, or
    /// provider required-artifact rules).
    #[error("invalid cache entry: {0}")]
    InvalidEntry(String),
    /// A fresh publication lock is currently held by another publisher.
    #[error("publication lock held for cache key `{0}`")]
    LockHeld(String),
    /// A canonical identity encoding field exceeded its u32 length prefix.
    #[error(transparent)]
    LengthPrefix(#[from] crate::semantic::extraction::LengthPrefixError),
    /// An artifact name failed the safe normalized relative-path contract.
    #[error(transparent)]
    UnsafeArtifactName(#[from] crate::semantic::extraction::ArtifactNameError),
}

/// Where retained raw artifact blobs are actually persisted.
///
/// The generic retention helpers are written against this narrow sink + sink
/// seam so they never depend on a concrete filesystem or database. The ZIP
/// artifact cache (task 3.3) provides a filesystem-backed implementation; tests
/// and derived-output shims can use the in-memory variant.
#[derive(Debug, Clone)]
pub(crate) enum ArtifactSink {
    /// An in-memory named-artifact map (contract/test doubles, derived shims).
    Memory(Arc<Mutex<BTreeMap<String, Vec<u8>>>>),
}

impl ArtifactSink {
    /// Create an empty in-memory sink.
    pub(crate) fn memory() -> Self {
        ArtifactSink::Memory(Arc::new(Mutex::new(BTreeMap::new())))
    }
}

/// A route registry that maps a [`ProviderId`] to its provider-owned
/// rehydrator. Storage owns the registry and dispatch; providers register their
/// rehydrator once at construction.
#[derive(Default)]
pub(crate) struct StorageRoutes {
    routes: BTreeMap<ProviderId, Box<dyn BundleRehydrator>>,
}

impl StorageRoutes {
    /// Register a rehydrator for a provider kind, replacing any prior route.
    pub(crate) fn register(&mut self, kind: ProviderId, rehydrator: Box<dyn BundleRehydrator>) {
        self.routes.insert(kind, rehydrator);
    }

    /// Generic, provider-agnostic retention: persist every named artifact in a
    /// bundle to a sink, keyed by the bundle identity. Never matches on
    /// provider-native types.
    pub(crate) fn retain_bundle(
        &self,
        sink: &ArtifactSink,
        bundle: &dyn ProviderArtifactBundle,
    ) -> RouteResult<RetentionReceipt> {
        let identity = bundle.identity().to_string();
        match sink {
            ArtifactSink::Memory(map) => {
                let mut map = map.lock().map_err(|_| StorageError::Io(std::io::Error::other("sink lock poisoned")))?;
                let mut stored = Vec::new();
                for name in bundle.manifest() {
                    if let Some(bytes) = bundle.artifact(&name) {
                        map.insert(format!("{identity}/{name}"), bytes.to_vec());
                        stored.push(name);
                    }
                }
                Ok(RetentionReceipt {
                    identity,
                    stored,
                    reused: false,
                })
            }
        }
    }

    /// Enum-driven rehydration dispatch: select the provider kind's route and
    /// reconstruct a bundle from named raw artifacts. The generic code here
    /// never deserializes provider-native types; the route does.
    pub(crate) fn retrieve_bundle(
        &self,
        kind: ProviderId,
        identity: &str,
        sink: &ArtifactSink,
    ) -> RouteResult<Box<dyn ProviderArtifactBundle>> {
        let route = self.routes.get(&kind).ok_or_else(|| StorageError::NoRoute(kind.to_string()))?;
        let read: BTreeMap<String, Vec<u8>> = match sink {
            ArtifactSink::Memory(map) => {
                let map = map.lock().map_err(|_| StorageError::Io(std::io::Error::other("sink lock poisoned")))?;
                // Collect every stored artifact whose key is prefixed by the identity.
                let prefix = format!("{identity}/");
                map.iter()
                    .filter(|(k, _)| k.starts_with(&prefix))
                    .map(|(k, v)| (k[prefix.len()..].to_string(), v.clone()))
                    .collect()
            }
        };
        if read.is_empty() {
            return Err(StorageError::Rehydrate(kind.to_string(), format!("no stored artifacts for `{identity}`")));
        }
        // Provider validation runs BEFORE rehydration so a malformed or
        // incomplete artifact set never reconstructs a bundle through the
        // generic dispatch (ocr-cache-key-invalidation: "Provider parsing
        // SHALL validate reusable artifact bundles").
        route.validate(&read)?;
        route.rehydrate(identity, read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::ProviderArtifactBundle;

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
    fn retain_bundle_writes_each_named_artifact() {
        let routes = StorageRoutes::default();
        let sink = ArtifactSink::memory();
        let bundle = TestBundle {
            data: b"{}".to_vec(),
        };
        let receipt = routes.retain_bundle(&sink, &bundle).unwrap();
        assert_eq!(receipt.identity, "test-bundle");
        assert_eq!(receipt.stored, vec!["body.json"]);
        let map = match &sink {
            ArtifactSink::Memory(m) => m.lock().unwrap(),
        };
        assert_eq!(map.get("test-bundle/body.json").map(|v| v.as_slice()), Some(b"{}".as_slice()));
    }

    #[test]
    fn retain_never_touches_provider_type() {
        // retain_bundle is generic over the trait object; the TestBundle here is
        // a stand-in for any concrete provider bundle.
        let routes = StorageRoutes::default();
        let sink = ArtifactSink::memory();
        let bundle = TestBundle {
            data: b"x".to_vec(),
        };
        let _ = routes.retain_bundle(&sink, &bundle).unwrap();
    }

    #[test]
    fn dispatch_selects_mineruroute_without_exposing_internals() {
        use crate::semantic::extraction::mineru::{MineruArtifactBundle, MineruRehydrator};

        let mut routes = StorageRoutes::default();
        routes.register(ProviderId::Mineru, Box::new(MineruRehydrator));
        let sink = ArtifactSink::memory();

        // Retain a VALID MinerU bundle through the generic helper (the
        // dispatch path validates required artifacts before rehydration).
        let bundle = MineruArtifactBundle::new(
            "mineru-1",
            std::collections::BTreeMap::from([
                ("paper.md".to_string(), b"# hi".to_vec()),
                ("paper_content_list_v2.json".to_string(), b"[]".to_vec()),
            ]),
        );
        let receipt = routes.retain_bundle(&sink, &bundle).unwrap();
        assert_eq!(receipt.identity, "mineru-1");
        assert_eq!(receipt.stored, vec!["paper.md", "paper_content_list_v2.json"]);

        // Rehydrate via enum-driven dispatch; the route validates the
        // required artifacts, then reconstructs the provider bundle without
        // generic storage matching its internals.
        let rehydrated = routes.retrieve_bundle(ProviderId::Mineru, "mineru-1", &sink).unwrap();
        assert_eq!(rehydrated.identity(), "mineru-1");
        assert_eq!(rehydrated.manifest(), vec!["paper.md", "paper_content_list_v2.json"]);
        assert_eq!(rehydrated.artifact("paper.md"), Some(b"# hi".as_slice()));
    }

    #[test]
    fn dispatch_rejects_invalid_bundles_before_rehydration() {
        use crate::semantic::extraction::mineru::{MineruArtifactBundle, MineruRehydrator};

        let mut routes = StorageRoutes::default();
        routes.register(ProviderId::Mineru, Box::new(MineruRehydrator));
        let sink = ArtifactSink::memory();

        // A bundle missing the required Markdown artifact: dispatch must
        // refuse to rehydrate it.
        let bundle = MineruArtifactBundle::new(
            "mineru-bad",
            std::collections::BTreeMap::from([("x_content_list_v2.json".to_string(), b"[]".to_vec())]),
        );
        routes.retain_bundle(&sink, &bundle).unwrap();
        let err = routes.retrieve_bundle(ProviderId::Mineru, "mineru-bad", &sink).unwrap_err();
        assert!(matches!(err, StorageError::InvalidEntry(_)), "expected InvalidEntry, got {err}");
    }

    #[test]
    fn unregistered_kind_reports_no_route() {
        let routes = StorageRoutes::default();
        let err = routes.retrieve_bundle(ProviderId::Mineru, "x", &ArtifactSink::memory()).unwrap_err();
        assert!(matches!(err, StorageError::NoRoute(_)));
    }
}
