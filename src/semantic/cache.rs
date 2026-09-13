//! Extraction artifact cache (task 3.3).
//!
//! Provides deterministic cache keys and a filesystem ZIP-backed cache for the
//! canonical provider artifact bundle. Cache keys incorporate attachment content
//! identity together with provider kind/version, extraction configuration, and
//! provider-document parser schema version so that metadata-only Zotero changes
//! do not invalidate extraction artifacts while attachment/processing identity
//! changes do.
//!
//! This module is synchronous (domain core); file I/O is done on a caller-supplied
//! blocking executor when invoked from async contexts.

// `allow` (not `expect`) because the cache is currently consumed only by its own
// tests until extraction acquisition (task 3.2) wires it; `expect` would be
// flagged unfulfilled under `--all-targets` since tests exercise every item.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::semantic::extraction::ProviderArtifactBundle;
use crate::semantic::provider::ProviderId;
use crate::semantic::storage::{RetentionReceipt, RouteResult, StorageError};

/// A deterministic extraction-artifact cache key.
///
/// Computed as SHA-256 over a domain-separated, length-prefixed composite so
/// equal inputs (attachment bytes + provider/processing identity) produce equal
/// keys and distinct ones produce distinct keys with no concatenation ambiguity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtractionCacheKey([u8; 32]);

impl ExtractionCacheKey {
    /// Derive a cache key from the identity dimensions.
    pub(crate) fn derive(
        attachment_digest: &[u8; 32],
        provider: ProviderId,
        provider_version: &str,
        config_digest: &[u8; 32],
        schema_id: &str,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"zotero-mcp/artifact-cache/v1\0");
        hasher.update(attachment_digest);
        put_bytes(&mut hasher, provider.to_string().as_bytes());
        put_bytes(&mut hasher, provider_version.as_bytes());
        hasher.update(config_digest);
        put_bytes(&mut hasher, schema_id.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        Self(digest)
    }

    /// The hex-encoded cache key, used as the ZIP file name.
    pub(crate) fn hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// Write a byte slice to the hasher with an unambiguous length prefix.
fn put_bytes(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

/// A filesystem cache of provider ZIP artifact bundles keyed by
/// [`ExtractionCacheKey`].
///
/// Stores the canonical provider artifact bundle (a ZIP containing the manifest
/// entries) under `<cache_dir>/<hex>.zip` with a safe write path: write to a
/// temp file in the same directory, then atomically rename into place. The
/// directory layout keeps raw ZIP files on disk (ZIP readers need `Read + Seek`)
/// rather than blobbing them into SQLite.
#[derive(Debug, Clone)]
pub(crate) struct ZipArtifactCache {
    dir: PathBuf,
}

impl ZipArtifactCache {
    /// Open a cache rooted at the given directory, creating it if absent.
    pub(crate) fn open<P: AsRef<Path>>(dir: P) -> std::io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
        })
    }

    /// Store a bundle's named artifacts as a ZIP under the cache key.
    ///
    /// Returns a [`RetentionReceipt`] describing what was stored. Writing the
    /// ZIP is serialized through the in-memory artifacts of the bundle (the
    /// bundle is the canonical cached artifact).
    pub(crate) fn put(
        &self,
        key: &ExtractionCacheKey,
        bundle: &dyn ProviderArtifactBundle,
    ) -> RouteResult<RetentionReceipt> {
        let identity = bundle.identity().to_string();
        let path = self.path_for(key);
        // Serialize the bundle's named artifacts into a temp ZIP in the same
        // directory, then atomically persist it under the target name.
        // `tempfile` gives collision-resistant temp names and removes the temp
        // file automatically if persistence fails (the `tempfile` crate is an
        // existing direct dependency).
        let mut tmp =
            tempfile::Builder::new().prefix(".").suffix(".tmp").tempfile_in(&self.dir).map_err(StorageError::Io)?;
        {
            let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(tmp.as_file_mut()));
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            let mut stored = Vec::new();
            for name in bundle.manifest() {
                if let Some(bytes) = bundle.artifact(&name) {
                    writer.start_file(&name, options).map_err(|e| StorageError::Zip(e.to_string()))?;
                    writer.write_all(bytes).map_err(StorageError::Io)?;
                    stored.push(name);
                }
            }
            writer.finish().map_err(|e| StorageError::Zip(e.to_string()))?;
        }
        // Atomically replace/create the target from the temp file.
        tmp.persist(&path).map_err(|e| StorageError::Io(std::io::Error::other(e.to_string())))?;
        Ok(RetentionReceipt {
            identity,
            stored: bundle.manifest(),
        })
    }

    /// Whether the cache already holds the given key.
    pub(crate) fn contains(&self, key: &ExtractionCacheKey) -> bool {
        self.path_for(key).is_file()
    }

    /// Rehydrate a bundle's named artifacts from the cached ZIP into an
    /// in-memory map (used to reconstruct a [`ProviderArtifactBundle`]).
    pub(crate) fn load_named(&self, key: &ExtractionCacheKey) -> RouteResult<BTreeMap<String, Vec<u8>>> {
        let path = self.path_for(key);
        let file = std::fs::File::open(&path).map_err(StorageError::Io)?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| StorageError::Zip(e.to_string()))?;
        let mut out = BTreeMap::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| StorageError::Zip(e.to_string()))?;
            let name = entry.name().to_string();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(StorageError::Io)?;
            out.insert(name, bytes);
        }
        Ok(out)
    }

    /// The on-disk path for a cache key.
    fn path_for(&self, key: &ExtractionCacheKey) -> PathBuf {
        self.dir.join(format!("{}.zip", key.hex()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::mineru::MineruArtifactBundle;

    #[test]
    fn cache_key_is_deterministic_and_distinguishes_dimensions() {
        let att = [7u8; 32];
        let cfg = [9u8; 32];
        let a = ExtractionCacheKey::derive(&att, ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1");
        let b = ExtractionCacheKey::derive(&att, ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1");
        assert_eq!(a, b, "equal dimensions must produce equal keys");
        // A different schema id changes the key.
        let c = ExtractionCacheKey::derive(&att, ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/2");
        assert_ne!(a, c);
        // A different attachment digest changes the key.
        let d = ExtractionCacheKey::derive(&[8u8; 32], ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1");
        assert_ne!(a, d);
        assert_eq!(a.hex().len(), 64);
    }

    #[test]
    fn zip_cache_round_trips_bundle() {
        let tmp = std::env::temp_dir().join(format!("zotero-mcp-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cache = ZipArtifactCache::open(&tmp).unwrap();
        let key = ExtractionCacheKey::derive(&[1u8; 32], ProviderId::Mineru, "2.6.0", &[2u8; 32], "schema/1");
        let bundle = MineruArtifactBundle::new(
            "mineru-1",
            BTreeMap::from([
                ("content_list_v2.json".to_string(), b"[{}]".to_vec()),
                ("markdown.md".to_string(), b"# hi".to_vec()),
            ]),
        );
        assert!(!cache.contains(&key));
        let receipt = cache.put(&key, &bundle).unwrap();
        assert_eq!(receipt.identity, "mineru-1");
        assert!(cache.contains(&key));
        let loaded = cache.load_named(&key).unwrap();
        assert_eq!(loaded.get("content_list_v2.json").map(|v| v.as_slice()), Some(b"[{}]".as_slice()));
        assert_eq!(loaded.get("markdown.md").map(|v| v.as_slice()), Some(b"# hi".as_slice()));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
