//! On-disk cache of translation-server answers (`design.md` D10).
//!
//! A preview and the write that follows it ask the server for the same identifiers; the cache
//! makes the second run free. Entries live in `<cache_dir>/translator/<sha256 of the key>.json`
//! and hold the server's answer (its item array, or the `501` not-found message), the server URL
//! and the fetch time. A translation is keyed by its normalised identifier (`doi:10.2307/4486062`),
//! an open-access PDF lookup by `oa:` and the DOI (`oa:doi:10.1371/journal.pone.0000308`, D11). They hold translations, never plans: duplicates and merges are recomputed
//! against the library on every run. The operations remove an entry once a write that used it
//! succeeded; unused entries expire after [`TRANSLATION_CACHE_TTL`], not-found answers (which public
//! sources also give transiently) after [`NOT_FOUND_TTL`]. Writes are atomic and an
//! unreadable entry is a miss, because the MCP server and the CLI may use the cache at once.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// How long an entry that no write consumed stays valid.
pub(crate) const TRANSLATION_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a not-found answer stays valid: long enough to cover a preview and its `--apply`,
/// short enough that a source's transient failure is not remembered for days.
pub(crate) const NOT_FOUND_TTL: Duration = Duration::from_secs(60 * 60);

/// The cache directory below `cache_dir`.
pub(crate) fn directory(cache_dir: &Path) -> PathBuf {
    cache_dir.join("translator")
}

/// A cached answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cached {
    Found(Vec<Value>),
    /// The server's `501` message.
    NotFound(String),
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    identifier: String,
    server: String,
    /// Seconds since the Unix epoch.
    fetched_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    items: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    not_found: Option<String>,
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs())
}

/// The translator cache; blocking file I/O (callers in async code use `spawn_blocking`).
#[derive(Debug, Clone)]
pub(crate) struct TranslationCache {
    dir: PathBuf,
}

impl TranslationCache {
    pub(crate) fn new(cache_dir: &Path) -> Self {
        Self {
            dir: directory(cache_dir),
        }
    }

    fn file_name(key: &str) -> String {
        format!("{}.json", hex::encode(Sha256::digest(key.as_bytes())))
    }

    /// The answer cached for `key` unless it is missing, unreadable, for another key or older
    /// than [`TRANSLATION_CACHE_TTL`] ([`NOT_FOUND_TTL`] for not-found answers) at `now`.
    pub(crate) fn get(&self, key: &str, now: SystemTime) -> Option<Cached> {
        let bytes = std::fs::read(self.dir.join(Self::file_name(key))).ok()?;
        let entry: Entry = serde_json::from_slice(&bytes).ok()?;
        let age = seconds(now).saturating_sub(entry.fetched_at);
        if entry.identifier != key || age > TRANSLATION_CACHE_TTL.as_secs() {
            return None;
        }
        match (entry.items, entry.not_found) {
            (Some(items), _) => Some(Cached::Found(items)),
            (None, Some(message)) if age <= NOT_FOUND_TTL.as_secs() => Some(Cached::NotFound(message)),
            (None, _) => None,
        }
    }

    /// Stores (or replaces) the answer for `key`, fetched from `server` at `now`.
    pub(crate) fn put(&self, key: &str, server: &str, answer: &Cached, now: SystemTime) -> std::io::Result<()> {
        let (items, not_found) = match answer {
            Cached::Found(items) => (Some(items.clone()), None),
            Cached::NotFound(message) => (None, Some(message.clone())),
        };
        let entry = Entry {
            identifier: key.to_owned(),
            server: server.to_owned(),
            fetched_at: seconds(now),
            items,
            not_found,
        };
        let bytes = serde_json::to_vec_pretty(&entry).map_err(std::io::Error::other)?;
        crate::atomic_file::write(&self.dir, &Self::file_name(key), &bytes)
    }

    /// Removes the entry for `key`; a missing entry is fine.
    pub(crate) fn remove(&self, key: &str) -> std::io::Result<()> {
        match std::fs::remove_file(self.dir.join(Self::file_name(key))) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::zotero::translation::identifier::Identifier;

    fn id(input: &str) -> String {
        Identifier::parse(input).expect(input).to_string()
    }

    #[test]
    fn answers_round_trip_until_they_expire() {
        let dir = tempfile::tempdir().expect("dir");
        let cache = TranslationCache::new(dir.path());
        let now = SystemTime::now();
        let doi = id("10.2307/4486062");
        assert_eq!(cache.get(&doi, now), None, "empty cache");
        let found = Cached::Found(vec![json!({"itemType": "book"})]);
        cache.put(&doi, "http://127.0.0.1:1969/", &found, now).expect("put");
        assert_eq!(cache.get(&doi, now), Some(found.clone()));
        assert_eq!(cache.get(&id("https://doi.org/10.2307/4486062"), now), Some(found), "keyed by the normalised form");
        let later = now + TRANSLATION_CACHE_TTL + Duration::from_secs(1);
        assert_eq!(cache.get(&doi, later), None, "expired");

        let missing = id("10.9999/missing");
        cache.put(&missing, "s", &Cached::NotFound("No items".into()), now).expect("put");
        assert_eq!(cache.get(&missing, now), Some(Cached::NotFound("No items".into())));
        let after_an_hour = now + NOT_FOUND_TTL + Duration::from_secs(1);
        assert_eq!(cache.get(&missing, after_an_hour), None, "not-found answers expire sooner");
        cache.remove(&missing).expect("remove");
        cache.remove(&missing).expect("removing twice is fine");
        assert_eq!(cache.get(&missing, now), None);
    }

    #[test]
    fn partial_or_foreign_entries_are_misses() {
        let dir = tempfile::tempdir().expect("dir");
        let cache = TranslationCache::new(dir.path());
        let doi = id("10.2307/4486062");
        std::fs::create_dir_all(directory(dir.path())).expect("dir");
        let path = directory(dir.path()).join(TranslationCache::file_name(&doi));
        std::fs::write(&path, b"{\"identifier\": \"doi:10.2307/44").expect("write");
        assert_eq!(cache.get(&doi, SystemTime::now()), None);
        std::fs::write(&path, br#"{"identifier": "doi:10.1/other", "server": "s", "fetched_at": 0, "items": []}"#)
            .expect("write");
        assert_eq!(cache.get(&doi, UNIX_EPOCH), None);
    }
}
