//! MinerU result-ZIP cache.
//!
//! The server's result ZIP is stored unchanged at `<cache_dir>/mineru/<key>.zip`.
//! The key is SHA-256 over canonical JSON of the attachment key, the Zotero
//! attachment `md5`, and the requested `tier` and `ocr_mode`, so metadata-only
//! Zotero changes keep the entry while a replaced PDF or changed options do not.
//!
//! Publication writes a temporary file in the same directory, `sync_all`s it
//! and renames it into place, so a reader never observes a partial entry. A
//! hit requires the ZIP to open and to contain `structured_content.json`; an
//! invalid entry is a miss and is overwritten by the next publication.
//!
//! This module is synchronous; async callers run it on a blocking executor.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The member every usable result ZIP must contain.
pub(crate) const STRUCTURED_CONTENT: &str = "structured_content.json";

/// Upper bound for the decompressed `structured_content.json` (defends against ZIP bombs).
const MAX_STRUCTURED_CONTENT_BYTES: u64 = 512 * 1024 * 1024;

/// Upper bound for one other decompressed member served by [`MineruCache::read_member`].
const MAX_MEMBER_BYTES: u64 = 64 * 1024 * 1024;

/// Cache failure. `InvalidEntry` and `Zip` describe ZIP content; `Io` is operational.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CacheError {
    #[error("zip archive error: {0}")]
    Zip(String),
    #[error("cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid result zip: {0}")]
    InvalidEntry(String),
    #[error("the result zip has no member {0:?}")]
    MissingMember(String),
}

/// A deterministic cache key (lowercase hex SHA-256).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CacheKey(String);

impl CacheKey {
    /// Derives the key. Fields are declared in alphabetical order so the JSON
    /// serialization is canonical.
    pub(crate) fn derive(attachment_key: &str, md5: Option<&str>, tier: Option<&str>, ocr_mode: &str) -> Self {
        #[derive(serde::Serialize)]
        struct Identity<'a> {
            attachment_key: &'a str,
            md5: Option<&'a str>,
            ocr_mode: &'a str,
            tier: Option<&'a str>,
        }
        let canonical = serde_json::to_vec(&Identity {
            attachment_key,
            md5,
            ocr_mode,
            tier,
        })
        // Serializing strings and options into JSON cannot fail.
        .unwrap_or_default();
        Self(hex::encode(Sha256::digest(canonical)))
    }

    pub(crate) fn hex(&self) -> &str {
        &self.0
    }
}

/// A filesystem cache of MinerU result ZIPs.
#[derive(Debug, Clone)]
pub(crate) struct MineruCache {
    dir: PathBuf,
}

impl MineruCache {
    /// A cache below `cache_dir`; `<cache_dir>/mineru` is created on first publication.
    pub(crate) fn new(cache_dir: impl AsRef<Path>) -> Self {
        Self {
            dir: cache_dir.as_ref().join("mineru"),
        }
    }

    /// Whether a valid entry exists. Missing and invalid entries are `Ok(false)`;
    /// only operational I/O failures are errors. Never mutates.
    pub(crate) fn contains(&self, key: &CacheKey) -> Result<bool, CacheError> {
        let path = self.path_for(key);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match validate_zip(file) {
            Ok(()) => Ok(true),
            Err(CacheError::Io(error)) => Err(error.into()),
            Err(error) => {
                tracing::warn!(cache_key = key.hex(), %error, "cached MinerU result cannot be reused");
                Ok(false)
            }
        }
    }

    /// Reads `structured_content.json` from the entry for `key`.
    pub(crate) fn read_structured_content(&self, key: &CacheKey) -> Result<Vec<u8>, CacheError> {
        read_structured_content(File::open(self.path_for(key))?)
    }

    /// Reads one named member (for example `markdown.md` or `images/x.png`) from the entry for `key`.
    /// A missing entry is an I/O `NotFound` error; a missing member is [`CacheError::MissingMember`].
    pub(crate) fn read_member(&self, key: &CacheKey, name: &str) -> Result<Vec<u8>, CacheError> {
        let mut archive = open_validated(File::open(self.path_for(key))?)?;
        let entry = match archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Err(CacheError::MissingMember(name.to_owned())),
            Err(error) => return Err(classify_zip_error(error)),
        };
        let mut bytes = Vec::new();
        entry.take(MAX_MEMBER_BYTES).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Reads every member under `images/` from the entry for `key`, by member name.
    pub(crate) fn read_images(&self, key: &CacheKey) -> Result<BTreeMap<String, Vec<u8>>, CacheError> {
        let mut archive = open_validated(File::open(self.path_for(key))?)?;
        let mut names = Vec::new();
        for name in archive.file_names() {
            let name = name.map_err(classify_zip_error)?;
            if name.starts_with("images/") && !name.ends_with('/') {
                names.push(name.to_string());
            }
        }
        let mut images = BTreeMap::new();
        for name in names {
            let entry = archive.by_name(&name).map_err(classify_zip_error)?;
            let mut bytes = Vec::new();
            entry.take(MAX_MEMBER_BYTES).read_to_end(&mut bytes)?;
            images.insert(name, bytes);
        }
        Ok(images)
    }

    /// Validates `zip` and stores it unchanged under the key, replacing any
    /// existing (invalid) entry.
    pub(crate) fn publish(&self, key: &CacheKey, zip: &[u8]) -> Result<(), CacheError> {
        validate_zip(Cursor::new(zip))?;
        crate::atomic_file::write(&self.dir, &format!("{}.zip", key.hex()), zip)?;
        Ok(())
    }

    fn path_for(&self, key: &CacheKey) -> PathBuf {
        self.dir.join(format!("{}.zip", key.hex()))
    }

    /// The number and total size of the cached result ZIPs. Reads only.
    pub(crate) fn usage(&self) -> std::io::Result<Usage> {
        directory_usage(&self.dir, "zip")
    }
}

/// A result image as a `data:` URL, when it is in a format embedding and chat endpoints read
/// (JPEG, PNG, GIF, WebP) and not empty.
pub(crate) fn image_data_url(name: &str, bytes: &[u8]) -> Option<String> {
    use base64::Engine as _;
    let mime = crate::zotero::service::mime_type_from_extension(name);
    let readable = matches!(mime, "image/jpeg" | "image/png" | "image/gif" | "image/webp");
    (readable && !bytes.is_empty())
        .then(|| format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// The width times the height of a JPEG, PNG, WebP or GIF image, read from its header; `None` for
/// other or malformed data.
pub(crate) fn image_pixels(bytes: &[u8]) -> Option<u64> {
    let be16 = |at: usize| Some(u64::from(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
    let be32 = |at: usize| Some(u64::from(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?)));
    let le = |at: usize, len: usize| {
        let field = bytes.get(at..at + len)?;
        Some(field.iter().rev().fold(0u64, |value, byte| value << 8 | u64::from(*byte)))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.get(12..16) == Some(b"IHDR") {
        return Some(be32(16)? * be32(20)?);
    }
    if bytes.starts_with(b"GIF8") {
        return Some(le(6, 2)? * le(8, 2)?);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return match bytes.get(12..16)? {
            // Lossy: 14-bit width and height after the frame tag and start code.
            b"VP8 " if bytes.get(23..26) == Some(&[0x9D, 0x01, 0x2A]) => {
                Some((le(26, 2)? & 0x3FFF) * (le(28, 2)? & 0x3FFF))
            }
            // Lossless: 14-bit width - 1 and height - 1 after the signature byte.
            b"VP8L" if bytes.get(20) == Some(&0x2F) => {
                let packed = le(21, 4)?;
                Some(((packed & 0x3FFF) + 1) * ((packed >> 14 & 0x3FFF) + 1))
            }
            // Extended: 24-bit canvas width - 1 and height - 1.
            b"VP8X" => Some((le(24, 3)? + 1) * (le(27, 3)? + 1)),
            _ => None,
        };
    }
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    // JPEG: walk the segments to the frame header (SOF0-SOF15 but DHT, JPG and DAC), which holds
    // the height and width.
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            0xFF => at += 1,
            0xD8 | 0x01 | 0xD0..=0xD7 => at += 2,
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => return Some(be16(at + 5)? * be16(at + 7)?),
            _ => at += 2 + usize::try_from(be16(at + 2)?).ok()?,
        }
    }
}

/// Entries and bytes of a cache directory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Usage {
    pub(crate) entries: u64,
    pub(crate) bytes: u64,
}

/// Counts the regular files with `extension` directly in `dir`, skipping in-flight temporary files
/// (their names start with a dot). A missing directory is an empty cache.
pub(crate) fn directory_usage(dir: &Path, extension: &str) -> std::io::Result<Usage> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Usage::default()),
        Err(error) => return Err(error),
    };
    let mut usage = Usage::default();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        if hidden || path.extension().is_none_or(|found| found != extension) {
            continue;
        }
        let metadata = entry.metadata()?;
        if metadata.is_file() {
            usage.entries += 1;
            usage.bytes += metadata.len();
        }
    }
    Ok(usage)
}

/// An entry name is unsafe when it is absolute (Unix, Windows or drive-letter)
/// or has a `..` component.
fn is_unsafe_name(name: &str) -> bool {
    name.starts_with(['/', '\\'])
        || name.as_bytes().get(1) == Some(&b':')
        || name.split(['/', '\\']).any(|component| component == "..")
}

/// Opens the archive, rejects unsafe entry names, and requires `structured_content.json`.
fn open_validated<R: Read + Seek>(reader: R) -> Result<zip::ZipArchive<R>, CacheError> {
    let archive = zip::ZipArchive::new(reader).map_err(classify_zip_error)?;
    let mut found = false;
    for name in archive.file_names() {
        let name = name.map_err(classify_zip_error)?;
        if is_unsafe_name(&name) {
            return Err(CacheError::InvalidEntry(format!("unsafe entry name {name:?}")));
        }
        found |= name == STRUCTURED_CONTENT;
    }
    if !found {
        return Err(CacheError::InvalidEntry(format!("missing {STRUCTURED_CONTENT}")));
    }
    Ok(archive)
}

fn validate_zip<R: Read + Seek>(reader: R) -> Result<(), CacheError> {
    open_validated(reader).map(drop)
}

/// Reads `structured_content.json` from a validated result ZIP.
pub(crate) fn read_structured_content<R: Read + Seek>(reader: R) -> Result<Vec<u8>, CacheError> {
    let mut archive = open_validated(reader)?;
    let entry = archive.by_name(STRUCTURED_CONTENT).map_err(classify_zip_error)?;
    let mut bytes = Vec::new();
    entry.take(MAX_STRUCTURED_CONTENT_BYTES).read_to_end(&mut bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidData {
            CacheError::InvalidEntry(format!("corrupt {STRUCTURED_CONTENT}: {error}"))
        } else {
            CacheError::Io(error)
        }
    })?;
    Ok(bytes)
}

fn classify_zip_error(error: zip::result::ZipError) -> CacheError {
    match error {
        zip::result::ZipError::Io(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
            CacheError::InvalidEntry("truncated ZIP archive".into())
        }
        zip::result::ZipError::Io(error) => CacheError::Io(error),
        error => CacheError::Zip(error.to_string()),
    }
}

#[cfg(test)]
pub(crate) fn test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).expect("starts entry");
        writer.write_all(bytes).expect("writes entry");
    }
    writer.finish().expect("finishes").into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_zip(content: &[u8]) -> Vec<u8> {
        test_zip(&[("markdown.md", b"# hi"), (STRUCTURED_CONTENT, content), ("images/page_0_image_0.png", b"png")])
    }

    #[test]
    fn image_pixels_come_from_the_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(7000u32.to_be_bytes());
        png.extend(8200u32.to_be_bytes());
        assert_eq!(image_pixels(&png), Some(57_400_000));
        // A JPEG with an APP0 segment before its frame header.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpeg.extend([0; 14]);
        jpeg.extend([0xFF, 0xC2, 0x00, 0x11, 0x08]);
        jpeg.extend(600u16.to_be_bytes());
        jpeg.extend(800u16.to_be_bytes());
        assert_eq!(image_pixels(&jpeg), Some(480_000));
        assert_eq!(image_pixels(&jpeg[..12]), None, "cut off before the frame header");
        assert_eq!(image_pixels(b"GIF89a\x58\x02\x20\x03"), Some(600 * 800));
        assert_eq!(image_pixels(b"GIF89a"), None);
        let webp = |chunk: &[u8], data: &[u8]| [b"RIFF\0\0\0\0WEBP".as_slice(), chunk, b"\0\0\0\0", data].concat();
        // Lossy: frame tag, start code, 14-bit width and height (top bits are scaling).
        let lossy = webp(b"VP8 ", &[0, 0, 0, 0x9D, 0x01, 0x2A, 0x58, 0x42, 0x20, 0x03]);
        assert_eq!(image_pixels(&lossy), Some(600 * 800));
        // Lossless: signature, then 14-bit width - 1 and height - 1.
        let packed: u32 = 599 | (799 << 14);
        let lossless = webp(b"VP8L", &[[0x2F].as_slice(), &packed.to_le_bytes()].concat());
        assert_eq!(image_pixels(&lossless), Some(600 * 800));
        // Extended: flags, then 24-bit canvas width - 1 and height - 1.
        let extended = webp(b"VP8X", &[0, 0, 0, 0, 0x57, 0x02, 0, 0x1F, 0x03, 0]);
        assert_eq!(image_pixels(&extended), Some(600 * 800));
    }

    #[test]
    fn key_is_deterministic_and_covers_every_dimension() {
        let base = CacheKey::derive("ATT1", Some("abc"), Some("flash"), "auto");
        assert_eq!(base, CacheKey::derive("ATT1", Some("abc"), Some("flash"), "auto"));
        assert_eq!(base.hex().len(), 64);
        assert_ne!(base, CacheKey::derive("ATT2", Some("abc"), Some("flash"), "auto"));
        assert_ne!(base, CacheKey::derive("ATT1", Some("abd"), Some("flash"), "auto"), "md5 change re-extracts");
        assert_ne!(base, CacheKey::derive("ATT1", None, Some("flash"), "auto"));
        assert_ne!(base, CacheKey::derive("ATT1", Some("abc"), None, "auto"));
        assert_ne!(base, CacheKey::derive("ATT1", Some("abc"), Some("flash"), "ocr"));
    }

    #[test]
    fn contains_never_creates_the_directory_and_publish_stores_the_zip_unchanged() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = MineruCache::new(temporary.path().join("not-created"));
        let key = CacheKey::derive("A", Some("m"), None, "auto");
        assert!(!cache.contains(&key).expect("missing entry"));
        assert!(!temporary.path().join("not-created").exists());

        let zip = valid_zip(b"{}");
        cache.publish(&key, &zip).expect("publishes");
        assert!(cache.contains(&key).expect("valid entry"));
        assert_eq!(std::fs::read(cache.path_for(&key)).expect("zip"), zip);
        assert!(cache.path_for(&key).starts_with(temporary.path().join("not-created/mineru")));
        assert_eq!(std::fs::read_dir(&cache.dir).expect("dir").count(), 1, "no temporary file remains");
    }

    #[test]
    fn corrupt_entries_are_misses_and_are_overwritten() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = MineruCache::new(temporary.path());
        let key = CacheKey::derive("A", None, None, "auto");
        std::fs::create_dir_all(&cache.dir).expect("dir");
        std::fs::write(cache.path_for(&key), b"not a zip at all").expect("writes");
        assert!(!cache.contains(&key).expect("corrupt entry is a miss"));

        cache.publish(&key, &valid_zip(b"{}")).expect("overwrites");
        assert!(cache.contains(&key).expect("valid entry"));
    }

    #[test]
    fn unsafe_names_and_missing_structured_content_are_rejected() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = MineruCache::new(temporary.path());
        let key = CacheKey::derive("A", None, None, "auto");
        for entries in [
            vec![(STRUCTURED_CONTENT, &b"{}"[..]), ("../escape.txt", b"x")],
            vec![(STRUCTURED_CONTENT, &b"{}"[..]), ("/abs.txt", b"x")],
            vec![(STRUCTURED_CONTENT, &b"{}"[..]), ("images/../../x.png", b"x")],
            vec![(STRUCTURED_CONTENT, &b"{}"[..]), ("C:/x.png", b"x")],
            vec![("markdown.md", &b"# only"[..])],
        ] {
            assert!(cache.publish(&key, &test_zip(&entries)).is_err(), "{entries:?} must be rejected");
        }
        assert!(!cache.contains(&key).expect("nothing was written"));
    }

    #[test]
    fn members_are_read_and_missing_ones_are_reported() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = MineruCache::new(temporary.path());
        let key = CacheKey::derive("A", None, None, "auto");
        assert!(matches!(cache.read_member(&key, "markdown.md"), Err(CacheError::Io(_))), "no entry");
        cache.publish(&key, &valid_zip(b"{}")).expect("publishes");
        assert_eq!(cache.read_member(&key, "markdown.md").expect("member"), b"# hi");
        assert_eq!(cache.read_member(&key, "images/page_0_image_0.png").expect("image"), b"png");
        assert!(matches!(cache.read_member(&key, "images/none.png"), Err(CacheError::MissingMember(_))));
        let images = cache.read_images(&key).expect("images");
        assert_eq!(images.into_iter().collect::<Vec<_>>(), [("images/page_0_image_0.png".to_owned(), b"png".to_vec())]);
    }

    #[test]
    fn usage_counts_published_zips_only() {
        let temporary = tempfile::tempdir().expect("temporary directory");
        let cache = MineruCache::new(temporary.path());
        assert_eq!(cache.usage().expect("missing directory"), Usage::default());
        let zip = valid_zip(b"{}");
        cache.publish(&CacheKey::derive("A", None, None, "auto"), &zip).expect("publishes");
        cache.publish(&CacheKey::derive("B", None, None, "auto"), &zip).expect("publishes");
        std::fs::write(cache.dir.join(".partial.zip"), b"x").expect("temporary file");
        std::fs::write(cache.dir.join("notes.txt"), b"x").expect("other file");
        assert_eq!(
            cache.usage().expect("usage"),
            Usage {
                entries: 2,
                bytes: 2 * zip.len() as u64
            }
        );
    }

    #[test]
    fn structured_content_is_read_from_the_zip() {
        let bytes = read_structured_content(Cursor::new(valid_zip(b"{\"pages\":[]}"))).expect("reads");
        assert_eq!(bytes, b"{\"pages\":[]}");
    }
}
