//! Curated Zotero indexing-source records.
//!
//! Semantic orchestration consumes these plain values, never generated SDK types or routing
//! internals: the configured [`LibraryIdentity`], item selectors, resolved parents and their
//! attachments with the [`AttachmentFreshnessIdentity`] that keys extraction caches and point
//! identities, and the [`SourceOutcome`] of a byte resolution.

use std::fmt;

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

use crate::zotero::client::Source;

/// Canonical ASCII library-type identity values (`users` or `groups`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryType {
    Users,
    Groups,
}

impl LibraryType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Groups => "groups",
        }
    }
}

impl fmt::Display for LibraryType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The configured Zotero library identity in validated canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct LibraryIdentity {
    pub library_type: LibraryType,
    pub library_id: u64,
}

impl LibraryIdentity {
    /// Builds the identity from an already-validated canonical library type
    /// and non-negative numeric library ID.
    pub const fn new(library_type: LibraryType, library_id: u64) -> Self {
        Self {
            library_type,
            library_id,
        }
    }
}

/// Errors produced while validating the attachment freshness identity.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum FreshnessContractError {
    #[error("attachment key must be exactly eight canonical uppercase ASCII alphanumeric characters: {value:?}")]
    InvalidAttachmentKey {
        value: String,
    },
    #[error("attachment filename must be non-empty and Unicode NFC: {value:?}")]
    InvalidFilename {
        value: String,
    },
    #[error("attachment md5 must be exactly 32 ASCII hexadecimal digits: {value:?}")]
    InvalidMd5 {
        value: String,
    },
    #[error("attachment mtime must be a non-negative decimal millisecond value: {value:?}")]
    InvalidMtime {
        value: String,
    },
}

/// Transport-independent Zotero attachment file freshness identity: library, attachment key,
/// filename, and Zotero's `md5` and `mtime` when present. Any change to a component invalidates
/// extraction reuse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttachmentFreshnessIdentity {
    pub(crate) library: LibraryIdentity,
    pub(crate) attachment_key: String,
    pub(crate) filename: String,
    /// Decoded MD5 digest, absent when Zotero metadata carries a null/empty value.
    pub(crate) md5: Option<[u8; 16]>,
    pub(crate) mtime_ms: Option<u64>,
}

impl AttachmentFreshnessIdentity {
    /// Builds and validates a freshness identity from metadata.
    ///
    /// `md5` accepts the raw Zotero representation (null/empty become absent; otherwise exactly 32
    /// ASCII hexadecimal digits in either case). `mtime_ms` must not be negative.
    pub(crate) fn new(
        library: LibraryIdentity,
        attachment_key: &str,
        filename: &str,
        md5: Option<&str>,
        mtime_ms: Option<i64>,
    ) -> Result<Self, FreshnessContractError> {
        if !is_item_key(attachment_key) {
            return Err(FreshnessContractError::InvalidAttachmentKey {
                value: attachment_key.to_owned(),
            });
        }
        if filename.is_empty() || !filename.chars().eq(filename.nfc()) {
            return Err(FreshnessContractError::InvalidFilename {
                value: filename.to_owned(),
            });
        }
        let md5 = match md5 {
            None | Some("") => None,
            Some(value) => {
                let mut digest = [0u8; 16];
                hex::decode_to_slice(value, &mut digest).map_err(|_| FreshnessContractError::InvalidMd5 {
                    value: value.to_owned(),
                })?;
                Some(digest)
            }
        };
        let mtime_ms = mtime_ms
            .map(|value| {
                u64::try_from(value).map_err(|_| FreshnessContractError::InvalidMtime {
                    value: value.to_string(),
                })
            })
            .transpose()?;
        Ok(Self {
            library,
            attachment_key: attachment_key.to_owned(),
            filename: filename.to_owned(),
            md5,
            mtime_ms,
        })
    }
}

/// Returns true when `value` is exactly eight uppercase ASCII letters or digits, the shape of a
/// Zotero item key.
pub(crate) fn is_item_key(value: &str) -> bool {
    value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Whether a declared Zotero `contentType` is the `application/pdf` media type, the sole
/// extraction target rule. Filename extensions never decide it; MinerU parsing remains the
/// content-validity boundary.
pub(crate) fn is_pdf(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.trim().parse::<mime::Mime>().ok())
        .is_some_and(|typed| typed == mime::APPLICATION_PDF)
}

/// The exact normalized form of an `--item` selector title.
///
/// Constructed only through [`TitleSelector::normalize`], which applies the
/// contract's normalization pipeline: Unicode NFC, trim of leading/trailing
/// Unicode `White_Space`, collapse of each interior `White_Space` run to one
/// ASCII space, and Unicode default case folding. Punctuation and accents are
/// preserved. Input is a `&str`, so it is structurally valid Unicode; bytes
/// that cannot decode to UTF-8 fail at the decode boundary before reaching
/// this constructor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TitleSelector {
    pub(crate) normalized: String,
}

impl TitleSelector {
    /// Normalizes an item-selector title into its exact comparison form.
    ///
    /// The stored payload title is never rewritten: comparison uses the
    /// normalized value while display and payload values keep the
    /// API-provided casing.
    pub(crate) fn normalize(input: &str) -> Self {
        use unicode_casefold::UnicodeCaseFold;
        use unicode_normalization::UnicodeNormalization;

        let nfc: String = input.nfc().collect();
        let trimmed = nfc.trim();
        let mut normalized = String::with_capacity(trimmed.len());
        let mut in_whitespace_run = false;
        for ch in trimmed.chars() {
            if ch.is_whitespace() {
                in_whitespace_run = true;
                continue;
            }
            if in_whitespace_run {
                normalized.push(' ');
                in_whitespace_run = false;
            }
            normalized.push(ch);
        }
        Self {
            normalized: normalized.case_fold().collect(),
        }
    }

    /// Compares a Zotero item title against this selector's normalized form.
    pub(crate) fn matches(&self, stored_title: &str) -> bool {
        *self == Self::normalize(stored_title)
    }
}

/// A brief disambiguator for an ambiguous title match (`zotero-indexing-
/// source-contract`): reported with the item key, title, item type, creators,
/// and date/year, never selecting the first API result silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TitleDisambiguator {
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) item_type: String,
    pub(crate) creators: String,
    pub(crate) date: String,
}

impl std::fmt::Display for TitleDisambiguator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}] {:?} by {} ({})", self.key, self.item_type, self.title, self.creators, self.date)
    }
}

/// An `--item` selector: a canonical item key (direct lookup), or a citation
/// key and then an exact normalized title (searched resolution).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ItemSelector {
    /// A syntactically valid Zotero item-key candidate; resolved by direct
    /// lookup without search.
    Key(String),
    /// The `citationKey` of one top-level item (exact, case-sensitive), else a
    /// title by exact normalized comparison, both over search results.
    CitationKeyOrTitle(String),
}

impl ItemSelector {
    /// Classifies a raw CLI selector value: an eight-character canonical item
    /// key candidate takes the direct-lookup path; everything else is searched
    /// as a citation key, then as an exact normalized title.
    pub(crate) fn parse(value: &str) -> Self {
        if is_item_key(value) {
            Self::Key(value.to_owned())
        } else {
            Self::CitationKeyOrTitle(value.to_owned())
        }
    }

    /// Whether the selector is empty once normalized (only white space).
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::CitationKeyOrTitle(value) if TitleSelector::normalize(value).normalized.is_empty())
    }
}

/// The `Zotero-Server-ID` of the local Zotero instance that produced an
/// observation. Web reads carry no server identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServerId(pub(crate) String);

impl std::fmt::Display for ServerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed outcome of resolving an attachment source.
///
/// Timeouts, connection failures, rate limits, server errors, authorization
/// failures, missing local files, and an isolated item/file `404` classify as
/// retryable or missing-byte states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceOutcome {
    /// A transient failure (transport, rate limit, server error) that a
    /// later retry may resolve.
    RetryablyUnavailable {
        reason: String,
    },
    /// The transport is not configured (e.g. no web API key) for this read.
    NotConfigured,
    /// Metadata exists but the file bytes could not be resolved.
    MissingBytes {
        reason: String,
    },
    /// The item is not an extraction target (not a PDF attachment of the
    /// parent, or trashed).
    IncompatibleAttachment {
        reason: String,
    },
}

/// One resolved parent item: its key, version and item `data` JSON (with the envelope `key` and
/// `version` merged in).
///
/// The optional `selected_attachment_key` records an attachment-first resolution: the parent was
/// reached through an attachment whose `parentItem` named it, so attachment resolution pins
/// exactly that child. It never enters any payload or point identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedParentItem {
    pub(crate) key: String,
    pub(crate) version: i64,
    pub(crate) data: serde_json::Value,
    /// The attachment key that referred to this parent during an
    /// attachment-first resolution, when one did.
    pub(crate) selected_attachment_key: Option<String>,
    /// The child attachments the listing that produced this parent returned, when one did.
    pub(crate) prefetched: Option<PrefetchedAttachments>,
}

/// Child attachments a library or collection listing returned alongside their parent, so
/// attachment resolution needs no further request. Only the service reading from the same
/// source uses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrefetchedAttachments {
    pub(crate) source: Source,
    /// Each attachment item as the listing returned it.
    pub(crate) items: Vec<serde_json::Value>,
}

impl ResolvedParentItem {
    pub(crate) fn new(
        key: String,
        version: i64,
        data: serde_json::Value,
        selected_attachment_key: Option<String>,
    ) -> Self {
        Self {
            key,
            version,
            data,
            selected_attachment_key,
            prefetched: None,
        }
    }

    /// The parent's title, when it has one.
    pub(crate) fn title(&self) -> Option<&str> {
        self.data.get("title").and_then(serde_json::Value::as_str)
    }

    /// A top-level attachment that is its own parent (pinned to itself).
    pub(crate) fn is_standalone_attachment(&self) -> bool {
        self.selected_attachment_key.as_deref() == Some(self.key.as_str())
    }

    /// The attachments a listing from `source` returned for this parent, if any.
    pub(crate) fn prefetched_from(&self, source: Source) -> Option<&PrefetchedAttachments> {
        self.prefetched.as_ref().filter(|prefetched| prefetched.source == source)
    }
}

/// How the resolved attachment's bytes are obtained at execution time.
///
/// `LocalStored` names an already validated local filesystem path (an imported file in
/// Zotero-managed storage, or the user's own linked file). `WebBinary` defers byte retrieval to
/// execution, which streams the web API's file download. URL-only attachments are never
/// downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttachmentSource {
    /// A validated local path.
    LocalStored {
        path: std::path::PathBuf,
    },
    /// Web storage bytes, downloaded only during execution; planning and dry runs never do.
    WebBinary,
}

/// A metadata-only observation of one PDF attachment under a verified parent: no local path or
/// byte stream, so planning can compare freshness and reuse cached extraction before asking the
/// source to resolve bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAttachmentMetadata {
    pub(crate) freshness: AttachmentFreshnessIdentity,
    /// The attachment's item `data` JSON (with the envelope `key` and `version` merged in).
    pub(crate) data: serde_json::Value,
}

impl ResolvedAttachmentMetadata {
    /// Validates the freshness identity (key, NFC filename, md5, mtime) of the attachment `data`.
    pub(crate) fn new(library: LibraryIdentity, data: serde_json::Value) -> Result<Self, FreshnessContractError> {
        let text = |field| data.get(field).and_then(serde_json::Value::as_str);
        let freshness = AttachmentFreshnessIdentity::new(
            library,
            text("key").unwrap_or(""),
            text("filename").unwrap_or(""),
            text("md5"),
            data.get("mtime").and_then(serde_json::Value::as_i64),
        )?;
        Ok(Self {
            freshness,
            data,
        })
    }

    fn text(&self, field: &str) -> Option<&str> {
        self.data.get(field).and_then(serde_json::Value::as_str)
    }

    /// The attachment key.
    pub(crate) fn key(&self) -> &str {
        &self.freshness.attachment_key
    }

    pub(crate) fn title(&self) -> Option<&str> {
        self.text("title")
    }

    pub(crate) fn link_mode(&self) -> Option<&str> {
        self.text("linkMode")
    }
}

/// One resolved attachment target: the freshness identity and link mode of its metadata, and the
/// resolved byte source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAttachmentTarget {
    pub(crate) freshness: AttachmentFreshnessIdentity,
    pub(crate) link_mode: Option<String>,
    pub(crate) source: AttachmentSource,
}

impl ResolvedAttachmentTarget {
    /// Adds the resolved byte source to a metadata-only observation.
    pub(crate) fn from_metadata(metadata: &ResolvedAttachmentMetadata, source: AttachmentSource) -> Self {
        Self {
            freshness: metadata.freshness.clone(),
            link_mode: metadata.link_mode().map(str::to_owned),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> LibraryIdentity {
        LibraryIdentity::new(LibraryType::Users, 42)
    }

    #[test]
    fn attachment_metadata_validates_its_freshness_identity() {
        let data = serde_json::json!({
            "key": "ATTACH34",
            "filename": "Paper.pdf",
            "md5": "a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "mtime": 1_699_999_999_999_i64,
        });
        let metadata = ResolvedAttachmentMetadata::new(library(), data).expect("valid metadata");
        assert_eq!(metadata.key(), "ATTACH34");
        assert_eq!(metadata.freshness.filename, "Paper.pdf");
        assert_eq!(metadata.freshness.md5.map(hex::encode).as_deref(), Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
        assert_eq!(metadata.freshness.mtime_ms, Some(1_699_999_999_999));

        // A non-NFC filename fails source validation.
        let non_nfc = serde_json::json!({"key": "ATTACH34", "filename": "\u{0065}\u{0301}cole.pdf"});
        let error = ResolvedAttachmentMetadata::new(library(), non_nfc).expect_err("non-NFC filename must fail");
        assert!(matches!(error, FreshnessContractError::InvalidFilename { .. }));
    }

    #[test]
    fn parses_canonical_library_types_only() {
        let parse = |value: &str| serde_json::from_value::<LibraryType>(serde_json::json!(value)).ok();
        assert_eq!(parse("users"), Some(LibraryType::Users));
        assert_eq!(parse("groups"), Some(LibraryType::Groups));
        assert_eq!(parse("user"), None);
        assert_eq!(parse("USERS"), None);
    }

    #[test]
    fn canonicalizes_uppercase_md5_and_normalizes_empty_to_absent() {
        let identity = |md5| AttachmentFreshnessIdentity::new(library(), "ABCD1234", "Report.pdf", md5, None);
        let upper = identity(Some("A1B2C3D4E5F60718293A4B5C6D7E8F90")).expect("valid md5");
        assert_eq!(upper.md5.map(hex::encode).as_deref(), Some("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
        assert_eq!(identity(Some("")).expect("empty md5 tolerated"), identity(None).expect("valid identity"));
    }

    #[test]
    fn rejects_invalid_freshness_components() {
        let identity =
            |key, filename, md5, mtime| AttachmentFreshnessIdentity::new(library(), key, filename, md5, mtime);
        assert_eq!(
            identity("SHORT", "Report.pdf", None, None),
            Err(FreshnessContractError::InvalidAttachmentKey {
                value: "SHORT".to_owned()
            })
        );
        assert!(matches!(
            identity("abcd1234", "Report.pdf", None, None),
            Err(FreshnessContractError::InvalidAttachmentKey { .. })
        ));
        assert!(matches!(
            identity("ABCD1234", "\u{0065}\u{0301}.pdf", None, None),
            Err(FreshnessContractError::InvalidFilename { .. })
        ));
        assert!(matches!(
            identity("ABCD1234", "Report.pdf", Some("a1b2"), None),
            Err(FreshnessContractError::InvalidMd5 { .. })
        ));
        assert!(matches!(
            identity("ABCD1234", "Report.pdf", None, Some(-4)),
            Err(FreshnessContractError::InvalidMtime { .. })
        ));
    }

    #[test]
    fn only_the_pdf_media_type_is_a_pdf() {
        assert!(is_pdf(Some("application/pdf")));
        assert!(is_pdf(Some("APPLICATION/PDF")));
        assert!(is_pdf(Some(" application/pdf ")));
        assert!(!is_pdf(Some("text/html; charset=utf-8")));
        assert!(!is_pdf(Some("")));
        assert!(!is_pdf(Some("not a mime")));
        assert!(!is_pdf(None));
    }
}
