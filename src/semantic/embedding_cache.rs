//! Disk cache of dense vectors: `<cache_dir>/embeddings/<vector-id>/<content-id>.vec`.
//!
//! The vector ID hashes the vector's definition with its endpoint's identity
//! ([`crate::semantic::profiles::Profiles::definition`]); the content ID hashes the texts sent
//! for one attachment or item, in order. The texts already carry everything they were composed
//! from (MinerU result, chunking, enrichment, metadata context, document prefix), so a hit can
//! never be stale. One file holds the vectors of one attachment (or item), in text order. The
//! cache only saves endpoint calls: deleting it changes nothing but the cost of the next sync.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::semantic::cache::Usage;

const MAGIC: &[u8; 4] = b"LBV1";
const EXTENSION: &str = "vec";

/// The embeddings directory below the cache directory.
#[derive(Debug, Clone)]
pub(crate) struct EmbeddingCache {
    dir: PathBuf,
}

/// Lowercase-hex SHA-256 over the canonical JSON of a vector definition.
pub(crate) fn vector_id(definition: &Value) -> String {
    // Serializing a JSON value cannot fail; serde_json sorts object keys.
    hex::encode(Sha256::digest(serde_json::to_vec(definition).unwrap_or_default()))
}

/// Lowercase-hex SHA-256 over the texts, each prefixed by its byte length.
pub(crate) fn content_id(texts: &[String]) -> String {
    let mut hasher = Sha256::new();
    for text in texts {
        hasher.update((text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    }
    hex::encode(hasher.finalize())
}

impl EmbeddingCache {
    pub(crate) fn new(cache_dir: &Path) -> Self {
        Self {
            dir: cache_dir.join("embeddings"),
        }
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.dir
    }

    fn path(&self, vector_id: &str, content_id: &str) -> PathBuf {
        self.dir.join(vector_id).join(format!("{content_id}.{EXTENSION}"))
    }

    /// The cached vectors; a missing, unreadable or malformed entry is a miss. Blocking.
    pub(crate) fn get(&self, vector_id: &str, content_id: &str, count: usize) -> Option<Vec<Vec<f32>>> {
        let bytes = std::fs::read(self.path(vector_id, content_id)).ok()?;
        decode(&bytes).filter(|vectors| vectors.len() == count)
    }

    /// Publishes the vectors atomically (temporary file, then rename). Blocking.
    pub(crate) fn put(&self, vector_id: &str, content_id: &str, vectors: &[Vec<f32>]) -> std::io::Result<()> {
        let path = self.path(vector_id, content_id);
        let dir = path.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&encode(vectors))?;
        file.persist(&path).map_err(|error| error.error)?;
        Ok(())
    }

    /// The number and total size of the cached files. Reads only.
    pub(crate) fn usage(&self) -> std::io::Result<Usage> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Usage::default()),
            Err(error) => return Err(error),
        };
        let mut usage = Usage::default();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let inner = crate::semantic::cache::directory_usage(&entry.path(), EXTENSION)?;
                usage.entries += inner.entries;
                usage.bytes += inner.bytes;
            }
        }
        Ok(usage)
    }
}

/// `MAGIC`, the vector count and width as little-endian `u32`, then the values as little-endian
/// `f32`, vector after vector.
fn encode(vectors: &[Vec<f32>]) -> Vec<u8> {
    let width = vectors.first().map_or(0, Vec::len);
    let mut bytes = Vec::with_capacity(12 + vectors.len() * width * 4);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(vectors.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(width as u32).to_le_bytes());
    for vector in vectors {
        for value in vector {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn decode(bytes: &[u8]) -> Option<Vec<Vec<f32>>> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let word = |at: usize| -> Option<usize> {
        let slice: [u8; 4] = rest.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(slice) as usize)
    };
    let (count, width) = (word(0)?, word(4)?);
    let values = rest.get(8..)?;
    if values.len() != count.checked_mul(width)?.checked_mul(4)? || (count > 0 && width == 0) {
        return None;
    }
    let floats: Vec<f32> = values.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
    Some(floats.chunks(width.max(1)).take(count).map(<[f32]>::to_vec).collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn vectors_round_trip_and_bad_entries_are_misses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = EmbeddingCache::new(dir.path());
        let vectors = vec![vec![0.5, -1.0, 2.25], vec![0.0, 1.0, 3.0]];
        assert_eq!(cache.get("v", "c", 2), None, "empty cache");
        cache.put("v", "c", &vectors).expect("writes");
        assert_eq!(cache.get("v", "c", 2), Some(vectors.clone()));
        assert_eq!(cache.get("v", "c", 3), None, "a different count is a miss");
        assert_eq!(cache.get("w", "c", 2), None, "another vector definition");
        let usage = cache.usage().expect("usage");
        assert_eq!(usage.entries, 1);
        assert_eq!(usage.bytes, 12 + 6 * 4);

        std::fs::write(cache.path("v", "c"), b"LBV1garbage").expect("corrupts");
        assert_eq!(cache.get("v", "c", 2), None, "a malformed entry is a miss");
        assert_eq!(decode(&encode(&[])), Some(Vec::new()));
    }

    #[test]
    fn ids_depend_on_every_input() {
        let base = content_id(&["a".into(), "b".into()]);
        assert_eq!(base, content_id(&["a".into(), "b".into()]));
        assert_ne!(base, content_id(&["ab".into()]), "lengths separate the texts");
        assert_ne!(base, content_id(&["b".into(), "a".into()]), "order matters");
        assert_eq!(vector_id(&json!({"a": 1, "b": 2})), vector_id(&json!({"b": 2, "a": 1})));
        assert_ne!(vector_id(&json!({"a": 1})), vector_id(&json!({"a": 2})));
    }
}
