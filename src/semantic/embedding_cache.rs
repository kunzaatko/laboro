//! Disk cache of dense vectors: `<cache_dir>/embeddings/v2/<vector-id>/<content-id>.vec`.
//!
//! The vector ID hashes the endpoint's identity (model or its `cache_as` name, and dimensions:
//! [`crate::semantic::embedding::EmbeddingConfig::identity`]); the content ID hashes the texts sent
//! for one attachment or item, in order. The texts already carry everything they were composed
//! from (MinerU result, chunking, enrichment, metadata context, document prefix), so a hit can
//! never be stale. Entries under the identity of earlier versions, which also hashed the adapter and
//! base URL, are read once and moved ([`EmbeddingCache::get_or_adopt`]). One file holds the vectors of one attachment (or item), in text order, each with
//! the usage share of the request that produced it ([`VectorUsage`]), so a hit still tells what
//! the vector cost to make. Version 1 entries (`<cache_dir>/embeddings/<vector-id>/`, without
//! usage) are not read. The cache only saves endpoint calls: deleting it changes nothing but the
//! cost of the next sync.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::semantic::cache::Usage;
use crate::semantic::usage::VectorUsage;

const MAGIC: &[u8; 4] = b"LBV2";
/// The entry format's directory below `<cache_dir>/embeddings`.
const VERSION_DIR: &str = "v2";
const EXTENSION: &str = "vec";
/// Unknown tokens in an entry.
const UNKNOWN_TOKENS: u64 = u64::MAX;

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
            dir: cache_dir.join("embeddings").join(VERSION_DIR),
        }
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.dir
    }

    fn path(&self, vector_id: &str, content_id: &str) -> PathBuf {
        self.dir.join(vector_id).join(format!("{content_id}.{EXTENSION}"))
    }

    /// The cached vectors with their usage shares; a missing, unreadable or malformed entry is a
    /// miss. Blocking.
    pub(crate) fn get(&self, vector_id: &str, content_id: &str, count: usize) -> Option<Entry> {
        let bytes = std::fs::read(self.path(vector_id, content_id)).ok()?;
        decode(&bytes).filter(|entry| entry.vectors.len() == count)
    }

    /// [`Self::get`], else the entry under `legacy`, moved to `vector_id`. Blocking.
    pub(crate) fn get_or_adopt(&self, vector_id: &str, legacy: &str, content_id: &str, count: usize) -> Option<Entry> {
        if let Some(entry) = self.get(vector_id, content_id, count) {
            return Some(entry);
        }
        let entry = self.get(legacy, content_id, count)?;
        let to = self.path(vector_id, content_id);
        let moved = to
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::rename(self.path(legacy, content_id), &to));
        if let Err(error) = moved {
            tracing::warn!(%error, "an embedding cache entry could not be moved to its new key");
        }
        Some(entry)
    }

    /// Publishes the entry atomically (temporary file, then rename). Blocking.
    pub(crate) fn put(&self, vector_id: &str, content_id: &str, entry: &Entry) -> std::io::Result<()> {
        let path = self.path(vector_id, content_id);
        let dir = path.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&encode(entry))?;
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

/// The vectors of one attachment (or item) and what each cost to make.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Entry {
    pub(crate) vectors: Vec<Vec<f32>>,
    /// Aligned with `vectors`.
    pub(crate) usage: Vec<VectorUsage>,
}

/// Bytes of one vector's usage: tokens (`u64`) and cost (`f64`).
const USAGE_BYTES: usize = 16;

/// `MAGIC`, the vector count and width as little-endian `u32`, each vector's usage (tokens as
/// little-endian `u64`, [`UNKNOWN_TOKENS`] when unknown; cost as little-endian `f64`, NaN when not
/// reported), then the values as little-endian `f32`, vector after vector.
fn encode(entry: &Entry) -> Vec<u8> {
    let vectors = &entry.vectors;
    let width = vectors.first().map_or(0, Vec::len);
    let mut bytes = Vec::with_capacity(12 + vectors.len() * (USAGE_BYTES + width * 4));
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(vectors.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(width as u32).to_le_bytes());
    for position in 0..vectors.len() {
        let usage = entry.usage.get(position).copied().unwrap_or_default();
        // An image vector's tokens are image tokens; its caller tells them apart.
        let tokens = usage.tokens.or(usage.image_tokens);
        bytes.extend_from_slice(&tokens.unwrap_or(UNKNOWN_TOKENS).to_le_bytes());
        bytes.extend_from_slice(&usage.cost.unwrap_or(f64::NAN).to_le_bytes());
    }
    for vector in vectors {
        for value in vector {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn decode(bytes: &[u8]) -> Option<Entry> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let word = |at: usize| -> Option<usize> {
        let slice: [u8; 4] = rest.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(slice) as usize)
    };
    let (count, width) = (word(0)?, word(4)?);
    let usage_end = 8 + count.checked_mul(USAGE_BYTES)?;
    let usage_bytes = rest.get(8..usage_end)?;
    let values = rest.get(usage_end..)?;
    if values.len() != count.checked_mul(width)?.checked_mul(4)? || (count > 0 && width == 0) {
        return None;
    }
    let usage = usage_bytes
        .as_chunks::<USAGE_BYTES>()
        .0
        .iter()
        .map(|record| {
            let (tokens, cost) = record.split_at(8);
            let tokens = u64::from_le_bytes(tokens.try_into().ok()?);
            let cost = f64::from_le_bytes(cost.try_into().ok()?);
            Some(VectorUsage {
                tokens: (tokens != UNKNOWN_TOKENS).then_some(tokens),
                image_tokens: None,
                cost: (!cost.is_nan()).then_some(cost),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let floats: Vec<f32> = values.as_chunks::<4>().0.iter().copied().map(f32::from_le_bytes).collect();
    Some(Entry {
        vectors: floats.chunks(width.max(1)).take(count).map(<[f32]>::to_vec).collect(),
        usage,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn vectors_round_trip_with_their_usage_and_bad_entries_are_misses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = EmbeddingCache::new(dir.path());
        let entry = Entry {
            vectors: vec![vec![0.5, -1.0, 2.25], vec![0.0, 1.0, 3.0]],
            usage: vec![
                VectorUsage {
                    tokens: Some(12),
                    cost: Some(0.25),
                    ..VectorUsage::default()
                },
                VectorUsage::default(),
            ],
        };
        assert_eq!(cache.get("v", "c", 2), None, "empty cache");
        cache.put("v", "c", &entry).expect("writes");
        assert_eq!(cache.get("v", "c", 2), Some(entry.clone()));
        assert_eq!(cache.get("v", "c", 3), None, "a different count is a miss");
        assert_eq!(cache.get("w", "c", 2), None, "another vector definition");
        let usage = cache.usage().expect("usage");
        assert_eq!(usage.entries, 1);
        assert_eq!(usage.bytes, 12 + 2 * 16 + 6 * 4);

        std::fs::write(cache.path("v", "c"), b"LBV2garbage").expect("corrupts");
        assert_eq!(cache.get("v", "c", 2), None, "a malformed entry is a miss");
        assert_eq!(decode(&encode(&Entry::default())), Some(Entry::default()));
    }

    #[test]
    fn an_entry_under_its_legacy_key_is_adopted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = EmbeddingCache::new(dir.path());
        let entry = Entry {
            vectors: vec![vec![1.0]],
            usage: vec![VectorUsage::default()],
        };
        cache.put("old", "c", &entry).expect("writes");
        assert_eq!(cache.get_or_adopt("new", "old", "c", 1), Some(entry.clone()));
        assert_eq!(cache.get("new", "c", 1), Some(entry), "moved to the new key");
        assert_eq!(cache.get("old", "c", 1), None);
        assert_eq!(cache.get_or_adopt("new", "old", "d", 1), None);
    }

    #[test]
    fn version_one_entries_are_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = EmbeddingCache::new(dir.path());
        let mut old = b"LBV1".to_vec();
        old.extend_from_slice(&1u32.to_le_bytes());
        old.extend_from_slice(&1u32.to_le_bytes());
        old.extend_from_slice(&1.0f32.to_le_bytes());
        let path = cache.path("v", "c");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, &old).expect("writes");
        assert_eq!(cache.get("v", "c", 1), None);
        let legacy = dir.path().join("embeddings").join("v").join("c.vec");
        std::fs::create_dir_all(legacy.parent().expect("parent")).expect("dir");
        std::fs::write(&legacy, &old).expect("writes");
        assert_eq!(cache.usage().expect("usage").entries, 1, "only the current directory counts");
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
