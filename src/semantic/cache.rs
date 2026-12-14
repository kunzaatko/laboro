//! Extraction artifact cache.
//!
//! A deterministic cache key plus a filesystem ZIP cache for the provider
//! artifact bundle. The key combines attachment freshness identity with the
//! provider version, extraction configuration, and parser schema identity, so
//! metadata-only Zotero changes do not invalidate extraction artifacts while
//! attachment or processing changes do.
//!
//! Extraction success is simply the presence of a valid entry: publication
//! writes a temporary ZIP in the cache directory, `sync_all`s it, validates it
//! completely, and atomically renames it into place. A reader therefore never
//! observes a partial entry, and an invalid entry is treated as a miss.
//!
//! This module is synchronous; async callers run it on a blocking executor.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::semantic::extraction::mineru::{MineruArtifactBundle, MineruParseError, validate_bundle_artifacts};
use crate::semantic::extraction::{ArtifactName, LengthPrefixError, UnsafeArtifactName, hash_u32_prefixed};
use crate::semantic::provider::ProviderId;

/// Cache failure. `InvalidEntry`, `Zip`, and `UnsafeArtifactName` describe the
/// stored content and mean the entry must be regenerated; `Io` is operational.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CacheError {
    #[error("zip archive error: {0}")]
    Zip(String),
    #[error("cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid cache entry: {0}")]
    InvalidEntry(String),
    #[error(transparent)]
    LengthPrefix(#[from] LengthPrefixError),
    #[error(transparent)]
    UnsafeArtifactName(#[from] UnsafeArtifactName),
}

impl From<MineruParseError> for CacheError {
    fn from(error: MineruParseError) -> Self {
        Self::InvalidEntry(error.to_string())
    }
}

/// A deterministic extraction-artifact cache key.
///
/// SHA-256 over a domain-separated, length-prefixed composite of the identity
/// dimensions, so equal inputs give equal keys with no concatenation
/// ambiguity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtractionCacheKey([u8; 32]);

impl ExtractionCacheKey {
    /// Derive a cache key from the identity dimensions. `freshness` is the
    /// canonical byte encoding of the attachment freshness identity; complete
    /// PDF bytes are deliberately not hashed.
    pub(crate) fn derive(
        freshness: &[u8],
        provider: ProviderId,
        provider_version: &str,
        config_digest: &[u8; 32],
        schema_id: &str,
    ) -> Result<Self, CacheError> {
        let mut hasher = Sha256::new();
        hasher.update(b"zotero-mcp/artifact-cache/v1\0");
        hash_u32_prefixed(&mut hasher, "attachment freshness", freshness)?;
        hash_u32_prefixed(&mut hasher, "provider kind", provider.to_string().as_bytes())?;
        hash_u32_prefixed(&mut hasher, "provider version", provider_version.as_bytes())?;
        // A fixed-width digest needs no length prefix.
        hasher.update(config_digest);
        hash_u32_prefixed(&mut hasher, "parser schema identity", schema_id.as_bytes())?;
        Ok(Self(hasher.finalize().into()))
    }

    /// The hex-encoded cache key, used as the ZIP file name.
    pub(crate) fn hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// A filesystem cache of provider ZIP bundles at `<dir>/<hex>.zip`.
#[derive(Debug, Clone)]
pub(crate) struct ZipArtifactCache {
    dir: PathBuf,
}

impl ZipArtifactCache {
    /// A cache rooted at `dir`; the directory is created on first publication.
    pub(crate) fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
        }
    }

    /// Whether a completely valid entry exists for the key. A missing entry is
    /// `Ok(false)`; invalid content is an error describing why. Never mutates.
    pub(crate) fn contains(&self, key: &ExtractionCacheKey) -> Result<bool, CacheError> {
        let path = self.path_for(key);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => return Err(CacheError::InvalidEntry(format!("non-regular cache entry for `{}`", key.hex()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        validated_archive(File::open(&path)?).map(|_| true)
    }

    /// Store a bundle as a validated ZIP under the key. A valid existing entry
    /// is kept; an invalid one is replaced.
    pub(crate) fn publish(&self, key: &ExtractionCacheKey, bundle: &MineruArtifactBundle) -> Result<(), CacheError> {
        let artifacts = bundle.artifacts();
        validate_bundle_artifacts(artifacts)?;

        if matches!(self.contains(key), Ok(true)) {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path_for(key);

        // Temporary ZIP in the final directory so the rename is atomic.
        let mut tmp =
            tempfile::Builder::new().prefix(&format!(".{}.", key.hex())).suffix(".tmp").tempfile_in(&self.dir)?;
        {
            let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(tmp.as_file_mut()));
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in artifacts {
                writer.start_file(name.as_str(), options).map_err(|e| CacheError::Zip(e.to_string()))?;
                writer.write_all(bytes)?;
            }
            writer.finish().map_err(|e| CacheError::Zip(e.to_string()))?;
        }
        tmp.as_file().sync_all()?;
        validated_archive(tmp.reopen()?)?;
        tmp.persist(&path).map_err(|e| CacheError::Io(std::io::Error::other(e.to_string())))?;
        sync_directory(&self.dir)?;
        Ok(())
    }

    fn path_for(&self, key: &ExtractionCacheKey) -> PathBuf {
        self.dir.join(format!("{}.zip", key.hex()))
    }
}

#[cfg(unix)]
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    match File::open(dir)?.sync_all() {
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        result => result,
    }
}

#[cfg(not(unix))]
fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Read and completely validate a ZIP: safe normalized names, no duplicates,
/// regular-file entries only, every entry read to EOF (exercising the CRC),
/// and the provider's required-artifact rules.
fn validated_archive(file: File) -> Result<BTreeMap<ArtifactName, Vec<u8>>, CacheError> {
    let mut archive = zip::ZipArchive::new(file).map_err(classify_zip_read_error)?;
    let mut out = BTreeMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(classify_zip_read_error)?;
        // When Unix type bits are present, anything other than a regular file
        // (symlink, FIFO, socket, device) is rejected.
        if let Some(mode) = entry.unix_mode()
            && mode & 0o170000 != 0o100000
            && mode & 0o170000 != 0
        {
            return Err(CacheError::InvalidEntry(format!(
                "non-regular zip entry `{}` (unix mode {mode:o})",
                entry.name()
            )));
        }
        let name = ArtifactName::try_from(entry.name())?;
        let mut bytes = Vec::new();
        // A CRC mismatch surfaces as `InvalidData`: corrupt content, not an
        // operational I/O failure.
        std::io::Read::read_to_end(&mut entry, &mut bytes).map_err(|error| {
            if error.kind() == std::io::ErrorKind::InvalidData {
                CacheError::InvalidEntry(format!("corrupt zip entry `{name}`: {error}"))
            } else {
                CacheError::Io(error)
            }
        })?;
        if out.insert(name, bytes).is_some() {
            return Err(CacheError::InvalidEntry("duplicate zip entry names after normalization".to_string()));
        }
    }
    validate_bundle_artifacts(&out)?;
    Ok(out)
}

fn classify_zip_read_error(error: zip::result::ZipError) -> CacheError {
    match error {
        zip::result::ZipError::Io(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            CacheError::InvalidEntry("truncated ZIP archive".into())
        }
        zip::result::ZipError::Io(error) => CacheError::Io(error),
        error => CacheError::Zip(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::artifact_map;
    use crate::semantic::extraction::mineru::MineruArtifactBundle;

    const STRUCTURED: &[u8] = br#"[[]]"#;

    fn test_key(tag: u8) -> ExtractionCacheKey {
        ExtractionCacheKey::derive(&[tag; 32], ProviderId::Mineru, "3.4.5", &[9u8; 32], "content_list_v2/1")
            .expect("test key derives")
    }

    fn bundle(markdown: &[u8]) -> MineruArtifactBundle {
        MineruArtifactBundle::new(artifact_map(&[
            ("paper.md", markdown),
            ("paper_content_list_v2.json", STRUCTURED),
            ("paper_middle.json", b"{}"),
        ]))
    }

    #[test]
    fn cache_key_is_deterministic_and_distinguishes_dimensions() {
        let cfg = [9u8; 32];
        let derive = |fresh: u8, version: &str, schema: &str| {
            ExtractionCacheKey::derive(&[fresh; 32], ProviderId::Mineru, version, &cfg, schema).expect("derives")
        };
        let a = derive(7, "2.6.0", "content_list_v2/1");
        assert_eq!(a, derive(7, "2.6.0", "content_list_v2/1"));
        assert_ne!(a, derive(7, "2.6.0", "content_list_v2/2"));
        assert_ne!(a, derive(8, "2.6.0", "content_list_v2/1"));
        assert_ne!(a, derive(7, "2.7.0", "content_list_v2/1"));
        assert_eq!(a.hex().len(), 64);
    }

    #[test]
    fn contains_never_creates_the_directory_and_publish_round_trips() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let dir = temporary.path().join("not-created");
        let cache = ZipArtifactCache::new(&dir);
        let key = test_key(1);
        assert!(!cache.contains(&key).expect("missing entry"));
        assert!(!dir.exists());

        cache.publish(&key, &bundle(b"# hi")).expect("publishes");
        assert!(cache.contains(&key).expect("valid entry"));
        let original = std::fs::read(cache.path_for(&key)).expect("final zip");
        cache.publish(&key, &bundle(b"# other")).expect("republish keeps the valid entry");
        assert_eq!(std::fs::read(cache.path_for(&key)).expect("final zip"), original);
        let leftovers = std::fs::read_dir(&dir).expect("dir").count();
        assert_eq!(leftovers, 1, "no temporary file remains");
    }

    #[test]
    fn invalid_entries_are_reported_and_replaced_on_publish() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = ZipArtifactCache::new(temporary.path());
        let key = test_key(2);
        std::fs::write(cache.path_for(&key), b"not a zip at all").expect("writes");
        assert!(cache.contains(&key).is_err(), "an invalid entry is never served");

        cache.publish(&key, &bundle(b"# ok")).expect("replaces the invalid entry");
        assert!(cache.contains(&key).expect("valid entry"));
    }

    #[test]
    fn unsafe_zip_entries_and_missing_required_artifacts_are_rejected() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = ZipArtifactCache::new(temporary.path());
        let key = test_key(3);
        let cases: [(&str, Option<&str>); 3] =
            [("../escape.txt", None), ("link.md", Some("target.pdf")), ("orphan.txt", None)];
        for (name, symlink_target) in cases {
            let mut file = tempfile::tempfile().expect("temp");
            {
                let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(&mut file));
                let options = zip::write::SimpleFileOptions::default();
                if let Some(target) = symlink_target {
                    writer.add_symlink(name, target, options).expect("starts symlink entry");
                } else {
                    writer.start_file(name, options).expect("starts entry");
                    writer.write_all(b"x").expect("writes entry");
                }
                writer.finish().expect("finishes");
            }
            assert!(validated_archive(file).is_err(), "{name} must invalidate the entry");
        }
        assert!(!cache.contains(&key).expect("nothing was written"));
    }
}
