//! Extraction artifact cache (tasks 3.3 / 3.3b).
//!
//! Provides deterministic cache keys and a filesystem ZIP-backed cache for the
//! canonical provider artifact bundle. Cache keys incorporate attachment
//! freshness identity together with provider kind/version, extraction
//! configuration, and provider-document parser schema identity so that
//! metadata-only Zotero changes do not invalidate extraction artifacts while
//! attachment/processing identity changes do.
//!
//! Publication is atomic and concurrency-safe: a unique temporary ZIP is
//! written in the final cache directory, synced, completely validated, and
//! atomically renamed into place while holding a create-if-absent per-key
//! publication lock. A valid final ZIP is never overwritten (first-valid-writer
//! reuse); an invalid one is removed before replacement. Publication locks and
//! orphaned temporary ZIPs older than the stale threshold (one hour by
//! default) are reclaimed during cache open and publication.
//!
//! This module is synchronous (domain core); file I/O is done on a caller-supplied
//! blocking executor when invoked from async contexts.

// `allow` (not `expect`) because the cache is currently consumed only by its
// own tests until extraction acquisition wires it into the orchestrator
// (task 3.6); `expect` would be flagged unfulfilled under `--all-targets`
// since tests exercise every item.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::semantic::extraction::{ProviderArtifactBundle, hash_u32_prefixed, validate_artifact_name};
use crate::semantic::provider::ProviderId;
use crate::semantic::storage::{BundleRehydrator, RetentionReceipt, RouteResult, StorageError};

/// The default age at which a publication lock or temporary ZIP is stale and
/// reclaimable (`ocr-cache-key-invalidation` fixes the one-hour threshold).
const DEFAULT_STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// A deterministic extraction-artifact cache key.
///
/// Computed as SHA-256 over a domain-separated, length-prefixed composite so
/// equal inputs (attachment freshness + provider/processing identity) produce
/// equal keys and distinct ones produce distinct keys with no concatenation
/// ambiguity. Every hashed field is encoded with the canonical `u32`
/// big-endian byte-length prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtractionCacheKey([u8; 32]);

impl ExtractionCacheKey {
    /// Derive a cache key from the identity dimensions.
    ///
    /// `freshness` is the canonical byte encoding of the attachment freshness
    /// identity (e.g. `AttachmentFreshnessIdentity::canonical_bytes`) — V1
    /// explicitly does NOT hash complete PDF bytes for staleness. The
    /// `config_digest` must already cover the exact package coordinate and the
    /// ordered effective extraction arguments.
    pub(crate) fn derive(
        freshness: &[u8],
        provider: ProviderId,
        provider_version: &str,
        config_digest: &[u8; 32],
        schema_id: &str,
    ) -> RouteResult<Self> {
        let mut hasher = Sha256::new();
        hasher.update(b"zotero-mcp/artifact-cache/v1\0");
        hash_u32_prefixed(&mut hasher, "attachment freshness", freshness)?;
        hash_u32_prefixed(&mut hasher, "provider kind", provider.to_string().as_bytes())?;
        hash_u32_prefixed(&mut hasher, "provider version", provider_version.as_bytes())?;
        // A fixed-width digest needs no length prefix.
        hasher.update(config_digest);
        hash_u32_prefixed(&mut hasher, "parser schema identity", schema_id.as_bytes())?;
        let digest: [u8; 32] = hasher.finalize().into();
        Ok(Self(digest))
    }

    /// The hex-encoded cache key, used as the ZIP file name.
    pub(crate) fn hex(&self) -> String {
        hex::encode(self.0)
    }
}

/// The filesystem-derived lifecycle state of one cache key
/// (`ocr-cache-key-invalidation`: "Cache entries SHALL expose
/// filesystem-derived lifecycle states").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
pub(crate) enum CacheEntryState {
    /// No final ZIP, live publication lock, or temporary publisher file.
    Missing,
    /// A live publication lock is held (or a publication is otherwise in
    /// flight); the entry is not yet readable.
    Publishing,
    /// A final ZIP exists and passed complete validation.
    Valid,
    /// A final ZIP exists but failed validation; it is removed on the next
    /// load/publication and the key requires regeneration.
    Invalid,
}

/// A filesystem cache of provider ZIP artifact bundles keyed by
/// [`ExtractionCacheKey`].
///
/// Stores the canonical provider artifact bundle (a ZIP containing the manifest
/// entries) under `<cache_dir>/<hex>.zip`. The directory layout keeps raw ZIP
/// files on disk (ZIP readers need `Read + Seek`) rather than blobbing them
/// into SQLite, and the cache directory (not the durable state directory) is
/// the retention location because entries are regenerable.
#[derive(Debug, Clone)]
pub(crate) struct ZipArtifactCache {
    dir: PathBuf,
    stale_after: Duration,
}

impl ZipArtifactCache {
    /// Validates and reads a cache entry without creating its directory,
    /// reclaiming locks, or removing invalid files. Used by non-mutating plans.
    pub(crate) fn peek_named(
        dir: &Path,
        key: &ExtractionCacheKey,
        validator: &dyn BundleRehydrator,
    ) -> RouteResult<Option<BTreeMap<String, Vec<u8>>>> {
        let view = Self {
            dir: dir.to_path_buf(),
            stale_after: DEFAULT_STALE_AFTER,
        };
        let path = view.path_for(key);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(StorageError::InvalidEntry(format!("non-regular cache entry for `{}`", key.hex())));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return if view.lock_is_live(key) || view.has_live_temp(key) {
                    Err(StorageError::LockHeld(key.hex()))
                } else {
                    Ok(None)
                };
            }
            Err(error) => return Err(StorageError::Io(error)),
        }
        view.validated_read(&path, validator).map(Some)
    }

    /// Open a cache rooted at the given directory, creating it if absent and
    /// sweeping publication locks and temporary ZIPs that exceeded the default
    /// stale threshold.
    pub(crate) fn open<P: AsRef<Path>>(dir: P) -> std::io::Result<Self> {
        Self::open_with_stale_threshold(dir, DEFAULT_STALE_AFTER)
    }

    /// Open a cache with an explicit stale-publication threshold (tests).
    fn open_with_stale_threshold<P: AsRef<Path>>(dir: P, stale_after: Duration) -> std::io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        let cache = Self {
            dir,
            stale_after,
        };
        cache.sweep_stale();
        Ok(cache)
    }

    /// Classify a key's lifecycle state from its final ZIP, publication lock,
    /// temporary publisher files, and validation result. Path existence alone
    /// never implies validity, and a non-regular final entry (e.g. a symlink)
    /// is invalid rather than followed.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn state(&self, key: &ExtractionCacheKey, validator: &dyn BundleRehydrator) -> CacheEntryState {
        let path = self.path_for(key);
        if self.is_regular_final(&path) {
            return match self.validated_read(&path, validator) {
                Ok(_) => CacheEntryState::Valid,
                Err(_) => CacheEntryState::Invalid,
            };
        }
        // A non-regular entry (symlink, directory, ...) at the final path is
        // invalid, not followed.
        if std::fs::symlink_metadata(&path).is_ok() {
            return CacheEntryState::Invalid;
        }
        if self.lock_is_live(key) || self.has_live_temp(key) {
            return CacheEntryState::Publishing;
        }
        CacheEntryState::Missing
    }

    /// Store a bundle's named artifacts as a validated ZIP under the cache
    /// key (task 3.3b publication protocol).
    ///
    /// Reclaims this key's stale publication remnants, acquires the
    /// create-if-absent per-key publication lock, never overwrites a valid
    /// final ZIP (an existing valid entry is validated and reused), removes an
    /// invalid one, writes a unique temporary ZIP in the final directory,
    /// syncs it, completely validates it, and atomically renames it into
    /// place. The lock carries owner/process and acquisition-time diagnostics
    /// and never affects cache identity.
    pub(crate) fn publish(
        &self,
        key: &ExtractionCacheKey,
        bundle: &dyn ProviderArtifactBundle,
        validator: &dyn BundleRehydrator,
    ) -> RouteResult<RetentionReceipt> {
        let identity = bundle.identity().to_string();

        // Build the validated name→bytes map from the bundle manifest.
        let mut artifacts = BTreeMap::new();
        let mut stored = Vec::new();
        for name in bundle.manifest() {
            let bytes = bundle
                .artifact(&name)
                .ok_or_else(|| StorageError::InvalidEntry(format!("bundle manifest entry `{name}` has no bytes")))?;
            validate_artifact_name(&name)?;
            if artifacts.insert(name.clone(), bytes.to_vec()).is_some() {
                return Err(StorageError::InvalidEntry(format!("duplicate artifact name `{name}`")));
            }
            stored.push(name);
        }
        validator.validate(&artifacts)?;

        self.sweep_stale_for_key(key);

        // Acquire the publication lock through atomic create-if-absent. The
        // token satisfies the owner/process/start-time diagnostics and lets
        // this publisher verify it still owns the lock before finalizing or
        // releasing it (a stale-lock reclaimer may have replaced it).
        let lock = self.lock_for(key);
        let token = next_lock_token();
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(mut file) => {
                writeln!(file, "{token}").ok();
                let _ = file.sync_all();
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Another publisher holds a fresh lock. Never clobber it: a
                // valid existing final entry can still be reused.
                let path = self.path_for(key);
                if self.final_is_valid(&path, validator) {
                    return Ok(RetentionReceipt {
                        identity,
                        stored,
                        reused: true,
                    });
                }
                return Err(StorageError::LockHeld(key.hex()));
            }
            Err(e) => return Err(StorageError::Io(e)),
        }

        let result = self.publish_locked(key, &artifacts, stored, identity, validator, &token);
        // Release the lock only if we still own it: a stale-lock reclaimer
        // may have replaced it while we ran, and removing the replacement
        // would break the new publisher's serialization.
        if self.owns_lock(key, &token) {
            let _ = std::fs::remove_file(&lock);
        }
        result
    }

    /// The lock-held publication body: assumes the caller holds the key's lock
    /// (token-verified at the mutation points).
    fn publish_locked(
        &self,
        key: &ExtractionCacheKey,
        artifacts: &BTreeMap<String, Vec<u8>>,
        stored: Vec<String>,
        identity: String,
        validator: &dyn BundleRehydrator,
        token: &str,
    ) -> RouteResult<RetentionReceipt> {
        let path = self.path_for(key);

        // While holding the lock, never overwrite a valid final ZIP (reading
        // a valid entry needs no exclusive ownership).
        if self.final_is_valid(&path, validator) {
            return Ok(RetentionReceipt {
                identity,
                stored,
                reused: true,
            });
        }

        // Mutations from here: confirm this publisher still owns the lock. A
        // publisher that ran past the stale threshold may have had its lock
        // reclaimed and replaced by another publisher.
        if !self.owns_lock(key, token) {
            return Err(StorageError::LockHeld(key.hex()));
        }
        // An existing non-valid entry (invalid content, symlink, or other
        // non-regular file) is removed before replacement.
        if std::fs::symlink_metadata(&path).is_ok() {
            remove_final_entry(&path)?;
        }

        // Unique temporary ZIP in the final cache directory (same filesystem,
        // so the later rename is atomic).
        let mut tmp = tempfile::Builder::new()
            .prefix(&format!(".{}.", key.hex()))
            .suffix(".tmp")
            .tempfile_in(&self.dir)
            .map_err(StorageError::Io)?;
        {
            let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(tmp.as_file_mut()));
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (name, bytes) in artifacts {
                writer.start_file(name, options).map_err(|e| StorageError::Zip(e.to_string()))?;
                writer.write_all(bytes).map_err(StorageError::Io)?;
            }
            writer.finish().map_err(|e| StorageError::Zip(e.to_string()))?;
        }
        // Sync the temporary file before publication (spec: sync_all before
        // finalization).
        tmp.as_file().sync_all().map_err(StorageError::Io)?;

        // Completely validate the written archive before publication: reopen
        // it and run the full traversal, CRC, name-safety, and provider
        // required-artifact validation.
        let temp_path = tmp.path().to_path_buf();
        self.validated_read(&temp_path, validator)?;

        // Re-confirm ownership right before the atomic rename: the guard
        // below is the mutation that could clobber another publisher's
        // result.
        if !self.owns_lock(key, token) {
            return Err(StorageError::LockHeld(key.hex()));
        }

        // Atomically rename into place. `persist` renames within the same
        // directory/filesystem (no-overwrite is already guaranteed by the
        // valid-final check above under the lock).
        tmp.persist(&path).map_err(|e| StorageError::Io(std::io::Error::other(e.to_string())))?;
        // Best-effort durability of the directory entry; the rename itself is
        // already atomic and complete on platforms without directory fsync.
        if let Ok(dir_file) = std::fs::File::open(&self.dir) {
            let _ = dir_file.sync_all();
        }

        Ok(RetentionReceipt {
            identity,
            stored,
            reused: false,
        })
    }

    /// Rehydrate a bundle's named artifacts from the cached ZIP into an
    /// in-memory map (used to reconstruct a [`ProviderArtifactBundle`]).
    ///
    /// Serves only a `valid` final ZIP: a final ZIP that fails ZIP traversal,
    /// CRC, name-safety, or provider required-artifact validation is reported
    /// as an invalid entry requiring regeneration. A confirmed-invalid entry
    /// is removed — but only under the per-key publication lock and only after
    /// re-checking it, so a concurrently published VALID replacement is never
    /// deleted, and transient I/O failures never delete anything.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    pub(crate) fn load_named(
        &self,
        key: &ExtractionCacheKey,
        validator: &dyn BundleRehydrator,
    ) -> RouteResult<BTreeMap<String, Vec<u8>>> {
        let path = self.path_for(key);
        if !self.is_regular_final(&path) {
            // A non-regular final entry (symlink, directory) is never served:
            // remove the entry itself — never following a symlink — so
            // regeneration can republish.
            if std::fs::symlink_metadata(&path).is_ok() {
                self.remove_under_lock(key, &path, |p| !self.is_regular_final(p));
            }
            return Err(StorageError::InvalidEntry(format!("no cache entry for key `{}`", key.hex())));
        }
        match self.validated_read(&path, validator) {
            Ok(map) => Ok(map),
            Err(e) => {
                if is_content_invalid(&e) {
                    self.remove_under_lock(key, &path, |p| self.validated_read(p, validator).is_err());
                }
                Err(e)
            }
        }
    }

    /// Remove an entry under the per-key publication lock, re-checking the
    /// removal predicate first so a concurrently published VALID replacement
    /// is never deleted. If a fresh publisher holds the lock, removal is
    /// skipped: the publisher's own existing-final handling owns the
    /// decision.
    #[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
    fn remove_under_lock(&self, key: &ExtractionCacheKey, path: &Path, still_invalid: impl Fn(&Path) -> bool) {
        let lock = self.lock_for(key);
        let token = next_lock_token();
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(mut file) => {
                writeln!(file, "{token}").ok();
                let _ = file.sync_all();
            }
            // A publisher is active (or the lock is unopenable): skip.
            Err(_) => return,
        }
        if still_invalid(path) {
            let _ = remove_final_entry(path);
        }
        if self.owns_lock(key, &token) {
            let _ = std::fs::remove_file(&lock);
        }
    }

    /// Read and completely validate a ZIP file: full entry traversal, safe
    /// normalized relative names, duplicate-name rejection, regular-file-only
    /// entry modes (symlinks and other special file types are rejected; an
    /// absent type declaration is accepted), and a full read of every entry
    /// to EOF (which exercises the ZIP CRC check), followed by the provider's
    /// required-artifact rules.
    fn validated_read(&self, path: &Path, validator: &dyn BundleRehydrator) -> RouteResult<BTreeMap<String, Vec<u8>>> {
        let file = std::fs::File::open(path).map_err(StorageError::Io)?;
        let mut archive = zip::ZipArchive::new(file).map_err(|e| StorageError::Zip(e.to_string()))?;
        let mut out = BTreeMap::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| StorageError::Zip(e.to_string()))?;
            // The bundle contract is regular files only: when Unix type bits
            // are present, anything other than a regular file (symlink, FIFO,
            // socket, device) is rejected. Producers that write no type bits
            // remain compatible.
            if entry.unix_mode().is_some_and(|mode| mode & 0o170000 != 0o100000 && mode & 0o170000 != 0) {
                let mode = entry.unix_mode().unwrap_or_default();
                return Err(StorageError::InvalidEntry(format!(
                    "non-regular zip entry `{}` (unix mode {mode:o})",
                    entry.name()
                )));
            }
            let name = entry.name().to_string();
            validate_artifact_name(&name)?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes).map_err(StorageError::Io)?;
            if out.insert(name, bytes).is_some() {
                return Err(StorageError::InvalidEntry("duplicate zip entry names after normalization".to_string()));
            }
        }
        validator.validate(&out)?;
        Ok(out)
    }

    /// Whether the key's publication lock exists and has not exceeded the
    /// stale threshold. A lock that exists but cannot be statted is treated
    /// as live (conservative); a missing lock is never live.
    fn lock_is_live(&self, key: &ExtractionCacheKey) -> bool {
        let lock = self.lock_for(key);
        if !lock.exists() {
            return false;
        }
        match std::fs::metadata(&lock).and_then(|m| m.modified()) {
            Ok(modified) => !self.is_stale(modified),
            Err(_) => true,
        }
    }

    /// Whether the lock still carries this publisher's token. A lock whose
    /// content differs (or is missing) was reclaimed and possibly replaced by
    /// another publisher.
    fn owns_lock(&self, key: &ExtractionCacheKey, token: &str) -> bool {
        std::fs::read_to_string(self.lock_for(key)).map(|content| content.trim() == token).unwrap_or(false)
    }

    /// Whether the final path is a regular, non-symlink file (a symlink to a
    /// valid ZIP elsewhere is NOT a valid final entry — cache loading never
    /// follows symlinks).
    fn is_regular_final(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).map(|m| m.is_file()).unwrap_or(false)
    }

    /// Whether the final path holds a completely valid entry.
    fn final_is_valid(&self, path: &Path, validator: &dyn BundleRehydrator) -> bool {
        self.is_regular_final(path) && self.validated_read(path, validator).is_ok()
    }

    /// Whether this key has a young (not stale) temporary publisher file —
    /// evidence of an in-flight publication even without a live lock.
    fn has_live_temp(&self, key: &ExtractionCacheKey) -> bool {
        self.key_temp_files(&key.hex()).iter().any(|temp| !self.path_is_stale(temp))
    }

    /// Remove this key's stale publication lock (when the lock itself is
    /// stale) and this key's stale temporary ZIPs (regardless of the lock:
    /// orphaned temps with no lock are reclaimed too). Only stale temps are
    /// removed, so a live publisher's young temporary file always survives —
    /// even one created by a publisher that acquired a lock this sweep just
    /// reclaimed.
    fn sweep_stale_for_key(&self, key: &ExtractionCacheKey) {
        match std::fs::metadata(self.lock_for(key)).and_then(|m| m.modified()) {
            Ok(modified) if self.is_stale(modified) => {
                let _ = std::fs::remove_file(self.lock_for(key));
            }
            _ => {}
        }
        self.remove_stale_key_temps(&key.hex());
    }

    /// Sweep the whole cache directory: remove publication locks older than
    /// the stale threshold (plus that key's stale temporary ZIPs) and
    /// orphaned temporary ZIPs older than the threshold.
    fn sweep_stale(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let stale = meta.modified().map(|m| self.is_stale(m)).unwrap_or(false);
            if !stale {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(hex) = name.strip_suffix(".lock") {
                let _ = std::fs::remove_file(entry.path());
                self.remove_stale_key_temps(hex);
            } else if name.starts_with('.') && name.ends_with(".tmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// The temporary publisher files currently present for one key.
    fn key_temp_files(&self, hex: &str) -> Vec<PathBuf> {
        let prefix = format!(".{hex}.");
        let mut temps = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return temps;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && name.ends_with(".tmp") {
                temps.push(entry.path());
            }
        }
        temps
    }

    /// Remove one key's STALE temporary publisher files. Age-filtered so a
    /// live publisher's young temporary file is never mistaken for an
    /// orphan.
    fn remove_stale_key_temps(&self, hex: &str) {
        for temp in self.key_temp_files(hex) {
            if self.path_is_stale(&temp) {
                let _ = std::fs::remove_file(&temp);
            }
        }
    }

    fn is_stale(&self, modified: SystemTime) -> bool {
        modified.elapsed().map(|age| age > self.stale_after).unwrap_or(false)
    }

    /// Whether a path's own mtime exceeds the stale threshold.
    fn path_is_stale(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .and_then(|m| m.modified())
            .map(|modified| self.is_stale(modified))
            .unwrap_or(false)
    }

    /// The on-disk final path for a cache key.
    fn path_for(&self, key: &ExtractionCacheKey) -> PathBuf {
        self.dir.join(format!("{}.zip", key.hex()))
    }

    /// The on-disk publication-lock path for a cache key.
    fn lock_for(&self, key: &ExtractionCacheKey) -> PathBuf {
        self.dir.join(format!("{}.lock", key.hex()))
    }
}

/// Wall-clock milliseconds since the UNIX epoch (lock diagnostics only).
fn unix_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default()
}

/// Remove an entry at a deterministic final path: a regular file or symlink
/// via `remove_file` (which removes the symlink itself, never its target),
/// falling back to directory removal for a pathological directory entry.
fn remove_final_entry(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(_) => std::fs::remove_dir_all(path),
    }
}

/// Monotonic publication-lock token, unique per process and per acquisition.
///
/// Satisfies the spec's owner/process/start-time lock diagnostics AND gives
/// each publisher an ownership check: before finalizing or releasing a lock,
/// the publisher verifies the lock still carries its token — a stale-lock
/// reclaimer may have removed and replaced the lock while the publisher ran.
fn next_lock_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("pid={} start_unix_ms={} seq={}", std::process::id(), unix_millis(), seq)
}

/// Whether an error confirms the entry's CONTENT is invalid (as opposed to a
/// transient or environmental I/O failure, which must never trigger entry
/// removal).
#[cfg_attr(not(test), expect(dead_code, reason = "deferred integration; wire in or delete (bd ZoteroMCP-irh)"))]
fn is_content_invalid(error: &StorageError) -> bool {
    matches!(error, StorageError::Zip(_) | StorageError::InvalidEntry(_) | StorageError::UnsafeArtifactName(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic::extraction::mineru::{MineruArtifactBundle, MineruRehydrator};
    use std::collections::BTreeMap as Map;

    fn test_key(tag: u8) -> ExtractionCacheKey {
        ExtractionCacheKey::derive(&[tag; 32], ProviderId::Mineru, "3.4.5", &[9u8; 32], "content_list_v2/1")
            .expect("test key derives")
    }

    fn mineru_bundle(identity: &str, markdown: &[u8], structured: &[u8]) -> MineruArtifactBundle {
        MineruArtifactBundle::new(
            identity,
            Map::from([
                ("paper.md".to_string(), markdown.to_vec()),
                ("paper_content_list_v2.json".to_string(), structured.to_vec()),
                ("paper_middle.json".to_string(), b"{}".to_vec()),
            ]),
        )
    }

    fn temp_cache(label: &str, stale_after: Duration) -> (ZipArtifactCache, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zotero-mcp-cache-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = ZipArtifactCache::open_with_stale_threshold(&dir, stale_after).expect("cache opens");
        (cache, dir)
    }

    const STRUCTURED: &[u8] = br#"[[]]"#;

    #[test]
    fn readonly_cache_lookup_never_creates_or_repairs_files() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let absent = temporary.path().join("not-created");
        let key = test_key(71);
        assert!(ZipArtifactCache::peek_named(&absent, &key, &MineruRehydrator).expect("missing cache").is_none());
        assert!(!absent.exists());
        let cache = ZipArtifactCache::open(&absent).expect("write cache");
        let path = cache.path_for(&key);
        std::fs::write(&path, b"not a ZIP").expect("invalid entry");
        assert!(ZipArtifactCache::peek_named(&absent, &key, &MineruRehydrator).is_err());
        assert_eq!(std::fs::read(&path).expect("invalid entry remains"), b"not a ZIP");
        std::fs::remove_file(&path).expect("test replaces invalid entry");
        let bundle = mineru_bundle("readonly", b"text", STRUCTURED);
        cache.publish(&key, &bundle, &MineruRehydrator).expect("publish validated bundle");
        let before = std::fs::read(&path).expect("ZIP");
        let artifacts = ZipArtifactCache::peek_named(&absent, &key, &MineruRehydrator)
            .expect("readonly validation")
            .expect("cache hit");
        assert_eq!(artifacts["paper.md"], b"text");
        assert_eq!(std::fs::read(&path).expect("same ZIP"), before);
    }

    #[test]
    fn cache_key_is_deterministic_and_distinguishes_dimensions() {
        let cfg = [9u8; 32];
        let a = ExtractionCacheKey::derive(&[7u8; 32], ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1")
            .expect("derives");
        let b = ExtractionCacheKey::derive(&[7u8; 32], ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1")
            .expect("derives");
        assert_eq!(a, b, "equal dimensions must produce equal keys");
        let c = ExtractionCacheKey::derive(&[7u8; 32], ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/2")
            .expect("derives");
        assert_ne!(a, c);
        let d = ExtractionCacheKey::derive(&[8u8; 32], ProviderId::Mineru, "2.6.0", &cfg, "content_list_v2/1")
            .expect("derives");
        assert_ne!(a, d);
        let e = ExtractionCacheKey::derive(&[7u8; 32], ProviderId::Mineru, "2.7.0", &cfg, "content_list_v2/1")
            .expect("derives");
        assert_ne!(a, e, "provider version participates in the key");
        assert_eq!(a.hex().len(), 64);
    }

    #[test]
    fn publish_then_load_round_trips_and_reuses_valid_entries() {
        let (cache, dir) = temp_cache("roundtrip", DEFAULT_STALE_AFTER);
        let key = test_key(1);
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Missing);

        let bundle = mineru_bundle("mineru-1", b"# hi", STRUCTURED);
        let receipt = cache.publish(&key, &bundle, &MineruRehydrator).expect("publishes");
        assert!(!receipt.reused);
        assert_eq!(receipt.stored, bundle.manifest());
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Valid);

        // Republishing the same key reuses the valid final ZIP without
        // overwriting it (no-clobber first-valid-writer).
        let original = std::fs::read(cache.path_for(&key)).expect("final zip");
        let receipt_again = cache.publish(&key, &bundle, &MineruRehydrator).expect("republishes");
        assert!(receipt_again.reused, "a valid final entry is reused, never overwritten");
        assert_eq!(std::fs::read(cache.path_for(&key)).expect("final zip"), original);

        // The loaded map rehydrates a bundle and a document deterministically.
        let loaded = cache.load_named(&key, &MineruRehydrator).expect("loads");
        assert_eq!(loaded.get("paper.md").map(|v| v.as_slice()), Some(b"# hi".as_slice()));
        let restored = MineruRehydrator.rehydrate("mineru-1", loaded).expect("rehydrates");
        assert_eq!(restored.manifest(), bundle.manifest());
        let _ = restored;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_final_entries_are_classified_removed_and_regenerated() {
        let (cache, dir) = temp_cache("invalid", DEFAULT_STALE_AFTER);
        let key = test_key(2);
        // Corrupt final ZIP bytes at the deterministic path.
        std::fs::write(cache.path_for(&key), b"not a zip at all").expect("writes");
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Invalid);
        assert!(cache.load_named(&key, &MineruRehydrator).is_err(), "an invalid entry is never served");
        assert!(!cache.path_for(&key).exists(), "load removes the invalid entry so regeneration can republish");

        // A structurally valid ZIP missing required artifacts is invalid too.
        let mut tmp = tempfile::NamedTempFile::new().expect("temp");
        {
            let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(&mut tmp));
            writer.start_file("orphan.txt", zip::write::SimpleFileOptions::default()).expect("starts");
            writer.write_all(b"no required artifacts").expect("writes");
            writer.finish().expect("finishes");
        }
        std::fs::copy(tmp.path(), cache.path_for(&key)).expect("copies");
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Invalid);
        assert!(cache.load_named(&key, &MineruRehydrator).is_err());
        assert!(!cache.path_for(&key).exists());

        // Regeneration republishes cleanly over the removed entry.
        let bundle = mineru_bundle("mineru-2", b"# ok", STRUCTURED);
        cache.publish(&key, &bundle, &MineruRehydrator).expect("republishes after invalid removal");
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Valid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsafe_zip_entries_are_rejected() {
        let (cache, dir) = temp_cache("unsafe", DEFAULT_STALE_AFTER);
        let key = test_key(3);

        // Traversal names and symlink-mode entries each make the entry
        // invalid. (Duplicate names cannot be crafted through `ZipWriter` —
        // zip 8.6 rejects them at write time — so the read-side duplicate
        // rejection remains a defensive check for archives from other
        // producers.)
        let cases: [(&str, Option<&str>, &str); 2] =
            [("../escape.txt", None, "parent traversal"), ("link.md", Some("target.pdf"), "symlink mode")];
        for (name, symlink_target, label) in cases {
            let mut tmp = tempfile::NamedTempFile::new().expect("temp");
            {
                let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(&mut tmp));
                let options = zip::write::SimpleFileOptions::default();
                if let Some(target) = symlink_target {
                    writer.add_symlink(name, target, options).expect("starts symlink entry");
                } else {
                    writer.start_file(name, options).expect("starts entry");
                    writer.write_all(b"x").expect("writes entry");
                }
                writer.finish().expect("finishes");
            }
            std::fs::copy(tmp.path(), cache.path_for(&key)).expect("copies");
            assert_eq!(
                cache.state(&key, &MineruRehydrator),
                CacheEntryState::Invalid,
                "{label} must invalidate the entry"
            );
            assert!(cache.load_named(&key, &MineruRehydrator).is_err());
            assert!(!cache.path_for(&key).exists(), "{label} entry is removed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_lock_without_final_is_publishing_and_blocks_new_publishers() {
        let (cache, dir) = temp_cache("lockheld", DEFAULT_STALE_AFTER);
        let key = test_key(4);
        std::fs::write(cache.lock_for(&key), b"pid=1\n").expect("writes lock");
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Publishing);

        let bundle = mineru_bundle("mineru-3", b"# x", STRUCTURED);
        let err = cache.publish(&key, &bundle, &MineruRehydrator).unwrap_err();
        assert!(matches!(err, StorageError::LockHeld(_)), "fresh foreign lock blocks publication: {err}");

        // A fresh lock plus an already valid final entry still serves reuse.
        let other = test_key(5);
        cache.publish(&other, &bundle, &MineruRehydrator).expect("publishes");
        std::fs::write(cache.lock_for(&other), b"pid=1\n").expect("writes lock");
        let receipt = cache.publish(&other, &bundle, &MineruRehydrator).expect("reuses under lock");
        assert!(receipt.reused);

        // A load against a publisher-held lock with an invalid final entry
        // reports the error but does NOT remove the entry: the active
        // publisher owns the existing-final decision.
        let third = test_key(9);
        std::fs::write(cache.path_for(&third), b"garbage").expect("writes invalid final");
        std::fs::write(cache.lock_for(&third), b"pid=1\n").expect("writes lock");
        assert!(cache.load_named(&third, &MineruRehydrator).is_err());
        assert!(cache.path_for(&third).exists(), "invalid-entry removal is skipped while a publisher holds the lock");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn young_temp_without_lock_classifies_as_publishing() {
        let (cache, dir) = temp_cache("temponly", DEFAULT_STALE_AFTER);
        let key = test_key(10);
        let temp = cache.dir.join(format!(".{}.abc.tmp", key.hex()));
        std::fs::write(&temp, b"partial").expect("writes temp");
        assert_eq!(
            cache.state(&key, &MineruRehydrator),
            CacheEntryState::Publishing,
            "a young temporary publisher file is lifecycle evidence even without a live lock"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_final_is_invalid_and_removed_without_following() {
        let (cache, dir) = temp_cache("symlinkfinal", DEFAULT_STALE_AFTER);
        let key = test_key(11);
        // Publish a valid entry under another key, then symlink this key's
        // final path to it.
        let donor = test_key(12);
        let bundle = mineru_bundle("mineru-6", b"# ok", STRUCTURED);
        cache.publish(&donor, &bundle, &MineruRehydrator).expect("publishes");
        std::os::unix::fs::symlink(cache.path_for(&donor), cache.path_for(&key)).expect("symlinks");

        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Invalid);
        assert!(cache.load_named(&key, &MineruRehydrator).is_err(), "symlinked finals are never served");
        assert!(!cache.path_for(&key).exists(), "the symlink itself is removed");
        assert!(cache.path_for(&donor).exists(), "the symlink target is never followed or harmed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_locks_and_temps_are_reclaimed() {
        // A zero threshold makes every existing lock/temp instantly stale.
        let (cache, dir) = temp_cache("stale", Duration::ZERO);
        let key = test_key(6);
        std::fs::write(cache.lock_for(&key), b"pid=1\n").expect("writes lock");
        let temp = cache.dir.join(format!(".{}.abc.tmp", key.hex()));
        std::fs::write(&temp, b"partial").expect("writes temp");

        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Missing);
        let bundle = mineru_bundle("mineru-4", b"# y", STRUCTURED);
        cache.publish(&key, &bundle, &MineruRehydrator).expect("publishes after stale reclaim");
        assert!(!cache.lock_for(&key).exists(), "stale lock removed");
        assert!(!temp.exists(), "stale temp removed");
        assert_eq!(cache.state(&key, &MineruRehydrator), CacheEntryState::Valid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_sweeps_stale_locks_across_keys() {
        let dir = std::env::temp_dir().join(format!("zotero-mcp-cache-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("creates");
        let key = test_key(7);
        std::fs::write(dir.join(format!("{}.lock", key.hex())), b"pid=1").expect("writes lock");
        std::fs::write(dir.join(format!(".{}.zz.tmp", key.hex())), b"partial").expect("writes temp");
        let _cache = ZipArtifactCache::open_with_stale_threshold(&dir, Duration::ZERO).expect("opens");
        assert!(!dir.join(format!("{}.lock", key.hex())).exists(), "open swept the stale lock");
        assert!(!dir.join(format!(".{}.zz.tmp", key.hex())).exists(), "open swept the stale temp");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn equivalent_publications_rehydrate_identical_documents() {
        let (cache, dir) = temp_cache("determinism", DEFAULT_STALE_AFTER);
        let key = test_key(8);
        let structured = br#"[ [ {"type":"title","bbox":[0,0,300,40],"content":{"level":1,"title_content":[{"type":"text","content":"Chapter One"}]}} ] ]"#;
        let bundle = mineru_bundle("mineru-5", b"# Chapter One", structured);
        cache.publish(&key, &bundle, &MineruRehydrator).expect("publishes");
        let loaded = cache.load_named(&key, &MineruRehydrator).expect("loads");
        let doc = MineruRehydrator.rehydrate_document("doc", loaded).expect("document derives");
        assert_eq!(
            serde_json::to_value(&doc).expect("serializes document")["elements"].as_array().expect("elements").len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
