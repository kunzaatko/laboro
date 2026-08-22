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
//! enum-driven: [`ProviderKind`] is the closed set of built-in providers, and
//! storage owns routing a [`ProviderKind`] to the provider-owned
//! [`BundleRehydrator`] that reconstructs a bundle without exposing its
//! internals to other storage code.

#![expect(dead_code, reason = "Phase-3 retention contracts consumed by caching and pipeline code")]

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::semantic::extraction::ProviderArtifactBundle;

/// The closed set of built-in content providers, used for enum-driven retention
/// dispatch. This mirrors the deliberate `PersistedProviderProvenance` union:
/// generic storage must enumerate its built-in providers to route rehydration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ProviderKind {
    /// MinerU document-extraction provider.
    Mineru,
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProviderKind::Mineru => write!(f, "mineru"),
        }
    }
}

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
}

/// Result type used by retention/retrieval routes.
pub(crate) type RouteResult<T> = Result<T, StorageError>;

/// Summary of what a retention run stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetentionReceipt {
    /// The stable bundle identity (cache key) that artifacts were stored under.
    pub(crate) identity: String,
    /// The named artifacts actually written.
    pub(crate) stored: Vec<String>,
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

/// A route registry that maps a [`ProviderKind`] to its provider-owned
/// rehydrator. Storage owns the registry and dispatch; providers register their
/// rehydrator once at construction.
#[derive(Default)]
pub(crate) struct StorageRoutes {
    routes: BTreeMap<ProviderKind, Box<dyn BundleRehydrator>>,
}

impl StorageRoutes {
    /// Register a rehydrator for a provider kind, replacing any prior route.
    pub(crate) fn register(&mut self, kind: ProviderKind, rehydrator: Box<dyn BundleRehydrator>) {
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
                })
            }
        }
    }

    /// Enum-driven rehydration dispatch: select the provider kind's route and
    /// reconstruct a bundle from named raw artifacts. The generic code here
    /// never deserializes provider-native types; the route does.
    pub(crate) fn retrieve_bundle(
        &self,
        kind: ProviderKind,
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
        routes.register(ProviderKind::Mineru, Box::new(MineruRehydrator));
        let sink = ArtifactSink::memory();

        // Retain a MinerU bundle through the generic helper.
        let bundle = MineruArtifactBundle::new(
            "mineru-1",
            std::collections::BTreeMap::from([("content_list_v2.json".to_string(), b"[]".to_vec())]),
        );
        let receipt = routes.retain_bundle(&sink, &bundle).unwrap();
        assert_eq!(receipt.identity, "mineru-1");
        assert_eq!(receipt.stored, vec!["content_list_v2.json"]);

        // Rehydrate via enum-driven dispatch; the route reconstructs the
        // provider bundle without generic storage matching its internals.
        let rehydrated = routes.retrieve_bundle(ProviderKind::Mineru, "mineru-1", &sink).unwrap();
        assert_eq!(rehydrated.identity(), "mineru-1");
        assert_eq!(rehydrated.manifest(), vec!["content_list_v2.json"]);
        assert_eq!(rehydrated.artifact("content_list_v2.json"), Some(b"[]".as_slice()));
    }

    #[test]
    fn unregistered_kind_reports_no_route() {
        let routes = StorageRoutes::default();
        let err = routes.retrieve_bundle(ProviderKind::Mineru, "x", &ArtifactSink::memory()).unwrap_err();
        assert!(matches!(err, StorageError::NoRoute(_)));
    }
}
